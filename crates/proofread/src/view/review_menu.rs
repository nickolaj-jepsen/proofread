//! The **Review** menu: the reviews a commit can start.
//!
//! Showing a commit is only looking at it; a review starts here and nowhere
//! else in the history, so browsing creates no reviews. Every item is a branch
//! review, two pinned revisions and a mode, so a review started from a commit
//! takes findings, marks and the handoff like any other and is reopened after a
//! restart. A side chosen as a branch tip is pinned by the branch's name, so
//! **Update review** follows the branch; a side chosen as a commit is pinned by
//! its full id, which always resolves to the same commit.
//!
//! The menu is built in two steps so that every way of opening it shares them:
//!
//! 1. [`Proofread::review_menu_state`] takes a snapshot of what the choice
//!    depends on: the commit, the branches that hold it, the ref last revealed,
//!    the checked-out branch and the default branch. It needs only the commit's
//!    id. Which branches hold a commit is a read of the history graph, made on
//!    the background executor by [`Proofread::prepare_review_menu`] (the
//!    window does that as a commit is shown); a menu opened before the answer
//!    is in lists the commit's own item and says it is still looking.
//! 2. [`review_items`] turns the snapshot into entries. It is pure, and each
//!    item says what it does: start a review, or why it cannot. Later items
//!    add entries (the review index's "new since", a pull request) by adding
//!    to the snapshot and to this function. A range of commits selected in
//!    the history is one of them: its item comes first in the menu of any
//!    commit the range holds.
//!
//! [`review_menu_button`] draws the header's button over those entries; the
//! other ways of opening the menu call the same two steps.

use std::collections::HashSet;

use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem, ShowContextMenu};
use proofread_comparison::{ReviewPreset, ReviewShape};
use proofread_extensions::ForgeBranchPull;
use proofread_git::{CommitHolding, HistoryEntry, RefKind, RefTip};
use proofread_ui_repositories::history::RowMenus;
use proofread_workspace_store::SavedSubject;

use super::review_since::Since;
use super::*;

/// One branch that holds the commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Branch {
    /// The full reference name, which is its identity.
    pub(super) name: String,
    /// The short name a review is pinned by and shown as: `topic`,
    /// `origin/x`.
    pub(super) display: String,
    /// The full id of its tip when the snapshot was read.
    pub(super) tip: String,
    /// Where it forked from the default branch, when it can be known.
    pub(super) fork: Option<String>,
    /// Whether it is a local branch rather than a remote-tracking one.
    pub(super) local: bool,
    /// How many commits each review of the commit on this branch covers.
    pub(super) counts: Counts,
}

/// How many commits the reviews a commit can start cover, where that is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// From the commit's first parent to the branch's tip.
    pub(super) to_tip: Option<usize>,
    /// From where the branch forked, up to the commit.
    pub(super) up_to_here: Option<usize>,
    /// The whole branch, from where it forked.
    pub(super) whole: Option<usize>,
}

/// A review of a branch against the default branch that already exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Existing {
    /// The short name of the branch.
    pub(super) branch: String,
    /// What the review is called.
    pub(super) name: String,
    /// Where it stands: "Drafting · 1 finding".
    pub(super) status: String,
}

/// What the branches say about a commit, once they are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Holding {
    /// The commit's first parent, `Some(None)` for a root commit, and `None`
    /// when the read failed and the commit is not the one on screen.
    pub(super) first_parent: Option<Option<String>>,
    /// Whether the default branch holds the commit.
    pub(super) on_default: bool,
    pub(super) branches: Vec<Branch>,
}

/// Everything the menu for one commit depends on.
#[derive(Clone, Debug)]
pub(super) struct MenuState {
    pub(super) commit: String,
    /// The first parent when it is already known (from the commit on screen);
    /// the outer `None` says it is not.
    pub(super) first_parent: Option<Option<String>>,
    /// For a merge on screen: the parent its header compares it against, which
    /// the item for the commit alone follows.
    pub(super) merge_parent: Option<ComparisonParent>,
    /// The branches that hold the commit, `None` while they are being read.
    pub(super) holding: Option<Holding>,
    /// The full name of the ref last revealed from the sidebar.
    pub(super) inspected: Option<String>,
    /// The full name of the ref the checkout stands on.
    pub(super) checked_out: Option<String>,
    /// The default branch: what the whole-branch review goes into.
    pub(super) default: Option<Branch>,
    /// The item that reviews the range of commits selected in the history,
    /// when the range holds this commit.
    pub(super) range: Option<MenuItem>,
    /// What the branches gained since their last review with work, for the
    /// branches that have one and whose read is in.
    pub(super) since: Vec<Since>,
    /// What is known of the pull request of the branch the menu is about.
    pub(super) pull: PullLook,
    /// The reviews of a whole branch that are already started.
    pub(super) existing: Vec<Existing>,
}

/// A pull request the forge found for a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PullFound {
    pub(super) number: u64,
    pub(super) title: String,
    /// The address the waiting list opens it by.
    pub(super) url: String,
    /// The full id of its head commit, when the provider said.
    pub(super) head: Option<String>,
    /// How the branch here differs from that head, once that is known.
    pub(super) note: PullNote,
    /// The name of the forge that holds it: "GitHub".
    pub(super) provider: String,
    /// The base and head the row would cover: the branch's fork and the
    /// pull request's head (the local tip when it did not say).
    span: Option<(String, String)>,
}

/// What the menu says of a pull request whose head may not be the local tip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum PullNote {
    /// Nothing to say: the head is the tip, or the provider did not name it.
    #[default]
    None,
    /// The commits between them are being counted.
    Reading,
    Says(String),
}

/// Where the look for the branch's pull request stands. Nothing is offered
/// unless it is found: no forge, no answer and a failed look all leave only
/// the local comparisons.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum PullLook {
    /// No look was made: the branch is not known, or no forge can be asked.
    #[default]
    Unasked,
    /// The forge is being asked.
    Looking,
    /// The forge has no open pull request for it, or could not say.
    Missing,
    Found(PullFound),
}

/// What an item does when it is chosen.
#[derive(Clone, Debug)]
pub(super) enum Action {
    /// Start, or return to, the review of this request.
    Start(BranchRequest),
    /// Review the named branch against the default, as the review picker's
    /// "Other branches" row does.
    Branch(String),
    /// Open this pull request as the review picker's waiting row does.
    Pull(String),
    /// Open the branch's own review at its tip, narrowed to what is new since
    /// the head the reviewer last read.
    NewSince {
        /// The full name of the branch.
        branch: String,
        since: proofread_workspace_store::SavedSince,
    },
    /// Hide the branch from the graph, or show it again (the eye's own work).
    ToggleHidden(String),
    /// Check the local branch out in the active checkout.
    CheckOut(String),
    /// Copy the branch's short name.
    CopyName(String),
}

/// One item of the menu: what it does, or why it cannot.
#[derive(Clone, Debug)]
pub(super) struct MenuItem {
    pub(super) kind: ReviewPreset,
    /// The branch whose section the item belongs to, when the menu has one
    /// section per branch.
    section: Option<String>,
    pub(super) label: String,
    /// What the item covers, in the trailing slot: "3 commits".
    pub(super) count: Option<String>,
    /// A muted second line for an item that works but needs a word.
    pub(super) note: Option<String>,
    pub(super) action: Result<Action, String>,
    /// The base and the head of the commits the item covers when its action
    /// is not a [`Action::Start`] that says so itself.
    span: Option<(String, String)>,
}

/// One entry of the menu.
#[derive(Clone, Debug)]
pub(super) enum Entry {
    Item(MenuItem),
    Separator,
    /// A muted heading over the items of one branch.
    Heading(String),
    /// A row held for an answer that is on its way, in the place the answer
    /// will fill.
    Note(String),
    /// The branch's pull request, as the waiting list offers it.
    Pull(PullFound),
    /// A row held in the pull request's slot while it is not there: the same
    /// height as the pull request's row (two lines), so the rows below it
    /// stay where they are when the answer comes.
    Slot(String),
    /// A command on the branch itself, as the sidebar's row offers it.
    Command(BranchCommand),
}

/// A command of a branch row's menu: not a review, so its id is its own.
#[derive(Clone, Debug)]
pub(super) struct BranchCommand {
    /// The tail of the item's id: `proofread-sidebar-branch-command/<part>`.
    pub(super) part: &'static str,
    pub(super) label: String,
    /// The key that does the same from the keyboard, in the trailing slot.
    pub(super) key: Option<String>,
    /// What it does, or why it cannot.
    pub(super) action: Result<Action, String>,
}

impl BranchCommand {
    fn id(&self) -> String {
        format!("proofread-sidebar-branch-command/{}", self.part)
    }
}

impl MenuItem {
    /// An item that belongs to no branch's section.
    pub(super) fn new(kind: ReviewPreset, label: String, action: Result<Action, String>) -> Self {
        Self {
            kind,
            section: None,
            label,
            count: None,
            note: None,
            action,
            span: None,
        }
    }

    fn in_section(mut self, section: Option<String>) -> Self {
        self.section = section;
        self
    }

    fn counted(mut self, count: Option<usize>) -> Self {
        self.count = count.map(commits);
        self
    }

    /// The tail of the ids of the item's count and note: `<kind>`, with
    /// `/<branch>` when the menu has a section per branch.
    fn part(&self) -> String {
        match &self.section {
            Some(branch) => format!("{}/{branch}", self.kind.token()),
            None => self.kind.token().to_owned(),
        }
    }

    /// The item's identity: `proofread-review-preset/<kind>`, with
    /// `/<branch>` when the menu has a section per branch.
    pub(super) fn id(&self) -> String {
        match &self.section {
            Some(branch) => format!("proofread-review-preset/{}/{branch}", self.kind.token()),
            None => format!("proofread-review-preset/{}", self.kind.token()),
        }
    }
}

/// "1 commit", "3 commits".
pub(super) fn commits(count: usize) -> String {
    format!("{count} {}", if count == 1 { "commit" } else { "commits" })
}

/// The branches the commit's items are about, in the order the plan gives:
/// the ref last revealed, the checked-out branch, the only local branch that
/// holds the commit, the only remote-tracking one when no local branch does,
/// else every candidate, one section each.
pub(super) fn chosen_branches<'a>(
    branches: &'a [Branch],
    inspected: Option<&str>,
    checked_out: Option<&str>,
) -> Vec<&'a Branch> {
    let named = |name: Option<&str>| {
        name.and_then(|name| branches.iter().find(|branch| branch.name == name))
    };
    if let Some(branch) = named(inspected).or_else(|| named(checked_out)) {
        return vec![branch];
    }
    let local: Vec<&Branch> = branches.iter().filter(|branch| branch.local).collect();
    if !local.is_empty() {
        return local;
    }
    branches.iter().collect()
}

/// The entries of the menu for a commit, in the order of intent (D2): what is
/// new since the last review, the branch's own review (or the whole branch),
/// its pull request, the partial ranges, then the commit alone. An item whose
/// diff another one already covers is left out. With `only`, the menu is for
/// that branch alone (a branch pill): its items, and not the commit's own.
pub(super) fn review_items(state: &MenuState, only: Option<&str>) -> Vec<Entry> {
    let commit = &state.commit;
    let pin = |id: &str| PinnedRevision::new(id, id);
    let first_parent = state.first_parent.clone().or_else(|| {
        state
            .holding
            .as_ref()
            .and_then(|held| held.first_parent.clone())
    });
    let mut entries = Vec::new();
    // A range selected in the history is what the reviewer chose last: its
    // item leads the commit's own menu.
    if let (None, Some(range)) = (only, &state.range) {
        entries.push(Entry::Item(range.clone()));
        entries.push(Entry::Separator);
    }
    let looking = |what: &str| Entry::Note(what.to_owned());

    let Some(holding) = &state.holding else {
        // The branches are still being read: the commit's own item is already
        // right, the rest follow when the answer is in, in the rows held
        // for them.
        entries.push(Entry::Item(alone(
            commit,
            &first_parent,
            state.merge_parent.as_ref(),
            None,
            "looking for its parent",
        )));
        entries.push(looking(LOOKING_FOR_BRANCHES));
        if state.pull == PullLook::Looking {
            entries.push(Entry::Slot(LOOKING_FOR_PULL.to_owned()));
        }
        return entries;
    };

    let mut sections = chosen_branches(
        &holding.branches,
        state.inspected.as_deref(),
        state.checked_out.as_deref(),
    );
    let on = (sections.len() == 1).then(|| sections[0].display.as_str());
    if let Some(only) = only {
        sections.retain(|branch| branch.name == only || branch.display == only);
        if sections.is_empty() {
            sections = holding
                .branches
                .iter()
                .filter(|branch| branch.name == only || branch.display == only)
                .collect();
        }
    }
    let several = sections.len() > 1;
    let default = state.default.as_ref();
    let mut body = Vec::new();
    for (position, branch) in sections.iter().enumerate() {
        if position > 0 {
            body.push(Entry::Separator);
        }
        if several {
            body.push(Entry::Heading(one_line(&branch.display)));
        }
        let section = section_of(several, branch);
        let on_branch = Some(branch.display.clone());
        let at_tip = branch.tip == *commit;
        let since = state.since.iter().find(|since| since.branch == branch.name);
        if let Some(since) = since {
            body.push(Entry::Item(since_item(since, branch, section.clone())));
        }
        // On the default branch there is nothing to compare it against.
        let against = default.filter(|default| !holding.on_default && default.name != branch.name);
        let existing = state
            .existing
            .iter()
            .find(|existing| existing.branch == branch.display);
        // The pull request of the branch (when it is the one the menu is
        // about) takes the slot after its own review, and replaces the plain
        // whole-branch item when it is the same diff: its head is the tip.
        let pull = if several {
            &PullLook::Unasked
        } else {
            &state.pull
        };
        let pull_replaces_whole = existing.is_none()
            && matches!(pull, PullLook::Found(found) if found.head.as_deref() == Some(branch.tip.as_str()));
        if let (Some(default), false) = (against, pull_replaces_whole) {
            let mut whole = MenuItem {
                kind: ReviewPreset::Branch,
                section: section.clone(),
                label: match existing {
                    Some(existing) => format!("Open \u{201c}{}\u{201d}", one_line(&existing.name)),
                    None => format!("Whole branch into {}", one_line(&default.display)),
                },
                count: None,
                note: None,
                action: Ok(Action::Branch(branch.name.clone())),
                span: branch.fork.clone().map(|fork| (fork, branch.tip.clone())),
            }
            .counted(branch.counts.whole);
            if let Some(existing) = existing {
                whole.count = Some(existing.status.clone());
            }
            body.push(Entry::Item(whole));
        }
        match pull {
            PullLook::Found(found) => {
                let mut found = found.clone();
                found.span = branch.fork.clone().map(|fork| {
                    (
                        fork,
                        found.head.clone().unwrap_or_else(|| branch.tip.clone()),
                    )
                });
                body.push(Entry::Pull(found));
            }
            PullLook::Looking => body.push(Entry::Slot(LOOKING_FOR_PULL.to_owned())),
            // The slot stays, quiet, so the rows below do not move up when
            // the answer is that there is none.
            PullLook::Missing => body.push(Entry::Slot(format!(
                "No pull request for {}",
                one_line(&branch.display)
            ))),
            PullLook::Unasked => {}
        }
        let parent = first_parent.clone().flatten();
        // A review that starts at the branch's fork is the whole branch (when
        // the commit's parent is the fork), or the commit alone (up to it).
        let parent_is_fork = parent.is_some() && parent.as_deref() == branch.fork.as_deref();
        if !at_tip {
            let to_tip = parent
                .clone()
                .map(|parent| {
                    Action::Start(
                        BranchRequest::new(
                            pin(&parent),
                            PinnedRevision::new(branch.display.clone(), branch.tip.clone()),
                            BranchComparisonMode::MergeBase,
                        )
                        .with_on(on_branch.clone())
                        .with_shape(Some(ReviewShape::new(ReviewPreset::ToTip))),
                    )
                })
                .ok_or_else(|| "it has no parent to compare with".to_owned());
            // From the fork to the tip is the whole branch, already offered.
            if !(parent_is_fork && against.is_some()) {
                body.push(Entry::Item(
                    MenuItem::new(
                        ReviewPreset::ToTip,
                        "This commit to the tip".to_owned(),
                        to_tip,
                    )
                    .in_section(section.clone())
                    .counted(branch.counts.to_tip),
                ));
            }
            // From the fork to the commit is the commit alone, offered last.
            if let (Some(default), false) = (against, parent_is_fork) {
                let up_to_here = branch
                    .fork
                    .as_deref()
                    .map(|fork| {
                        Action::Start(
                            BranchRequest::new(
                                pin(fork),
                                pin(commit),
                                BranchComparisonMode::MergeBase,
                            )
                            .with_on(on_branch.clone())
                            .with_shape(Some(ReviewShape::new(ReviewPreset::UpToHere))),
                        )
                    })
                    .ok_or_else(|| {
                        format!(
                            "{} shares no history with {}",
                            one_line(&branch.display),
                            one_line(&default.display)
                        )
                    });
                body.push(Entry::Item(
                    MenuItem::new(
                        ReviewPreset::UpToHere,
                        "Branch up to this commit".to_owned(),
                        up_to_here,
                    )
                    .in_section(section)
                    .counted(branch.counts.up_to_here),
                ));
            }
        }
    }
    entries.extend(body.iter().cloned());
    if only.is_none() {
        if !body.is_empty() {
            entries.push(Entry::Separator);
        }
        entries.push(Entry::Item(alone(
            commit,
            &first_parent,
            state.merge_parent.as_ref(),
            on,
            "its parent could not be read",
        )));
    }
    entries
}

fn section_of(several: bool, branch: &Branch) -> Option<String> {
    several.then(|| branch.display.clone())
}

/// A name that comes from the repository or the forge, on one line: no control
/// character can start a second row or hide behind a first.
pub(super) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// *New since your last review*: the branch's own review, at its tip, with
/// the scope on from the head of the last review with work. A branch that was
/// rewritten has no "on top of" to read, so the scope compares its old head
/// and its tip as they are, tip to tip.
fn since_item(since: &Since, branch: &Branch, section: Option<String>) -> MenuItem {
    let new_since = || Action::NewSince {
        branch: branch.name.clone(),
        since: proofread_workspace_store::SavedSince {
            from: since.head.clone(),
            commits: since.count,
            rewritten: since.rewritten,
            shown: true,
        },
    };
    let mut item = if since.rewritten {
        let mut item = MenuItem::new(
            ReviewPreset::Since,
            "Changes since your last review".to_owned(),
            Ok(new_since()),
        );
        item.note = Some("The branch was rewritten".to_owned());
        item
    } else if since.count == 0 {
        MenuItem::new(
            ReviewPreset::Since,
            "New since your last review".to_owned(),
            Err(format!(
                "Nothing new since your review on {}",
                one_line(&since.reviewed_on)
            )),
        )
    } else {
        MenuItem::new(
            ReviewPreset::Since,
            "New since your last review".to_owned(),
            Ok(new_since()),
        )
        .counted(Some(since.count))
    };
    item.section = section;
    item.span = Some((since.head.clone(), branch.tip.clone()));
    item
}

/// Whether `url` is the address of pull request `number` of `repository`
/// (`https://host/owner/name`): under the repository's own address, with no
/// query, fragment, credential or `..`, and ending in the number.
fn pull_is_in(url: &str, repository: &str, number: u64) -> bool {
    let repository = repository.trim_end_matches('/').to_ascii_lowercase();
    let Some(rest) = url
        .to_ascii_lowercase()
        .strip_prefix(&format!("{repository}/"))
        .map(str::to_owned)
    else {
        return false;
    };
    let segments: Vec<&str> = rest.split('/').collect();
    !rest.contains(['?', '#', '@', '\\'])
        && segments
            .iter()
            .all(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
        && segments.last() == Some(&number.to_string().as_str())
}

/// Why a range waits while the branch that names its review is read.
const LOOKING_FOR_BRANCH: &str = "Looking for its branch…";

/// What the menu says while the branches that hold the commit are read.
const LOOKING_FOR_BRANCHES: &str = "Looking for this commit\u{2019}s branch…";

/// A second line that says nothing, so a row has the height of one that does.
const HELD_LINE: &str = "\u{a0}";

/// What a pull request row says when its head is the local tip.
const SAME_AS_LOCAL: &str = "Same as the local branch";

/// The held second line of a pull request row whose head is being compared
/// with the local tip.
const COMPARING_WITH_LOCAL: &str = "Comparing with the local branch\u{2026}";

/// What the menu says while the forge is asked for the pull request.
const LOOKING_FOR_PULL: &str = "Looking for a pull request…";

/// Whether the entries still wait for an answer that will change them.
fn waiting_for_answer(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| match entry {
        Entry::Note(words) => words == LOOKING_FOR_BRANCHES,
        Entry::Slot(words) => words == LOOKING_FOR_PULL,
        Entry::Pull(pull) => pull.note == PullNote::Reading,
        _ => false,
    })
}

/// The branch whose pull request the menu offers: the one the commit's items
/// are about (or the pill's branch), unless it is the default branch, whose
/// pull requests are not the commit's.
pub(super) fn pull_branch<'a>(state: &'a MenuState, only: Option<&str>) -> Option<&'a Branch> {
    let holding = state.holding.as_ref()?;
    let branch = match only {
        Some(only) => holding
            .branches
            .iter()
            .find(|branch| branch.name == only || branch.display == only)?,
        None => {
            let chosen = chosen_branches(
                &holding.branches,
                state.inspected.as_deref(),
                state.checked_out.as_deref(),
            );
            if chosen.len() != 1 {
                return None;
            }
            chosen[0]
        }
    };
    let default = state.default.as_ref();
    (default.is_none_or(|default| default.name != branch.name)).then_some(branch)
}

/// The name a forge knows the branch's head by: a remote-tracking branch's is
/// its name without the remote.
fn head_name(branch: &Branch) -> &str {
    if branch.local {
        &branch.display
    } else {
        branch
            .display
            .split_once('/')
            .map_or(&branch.display, |(_, name)| name)
    }
}

/// *This commit alone*: its first parent to it, in merge-base mode. While the
/// parent is not known, the item says why: `unknown`.
fn alone(
    commit: &str,
    first_parent: &Option<Option<String>>,
    merge_parent: Option<&ComparisonParent>,
    on: Option<&str>,
    unknown: &str,
) -> MenuItem {
    let pin = |id: &str| PinnedRevision::new(id, id);
    // A merge is read against the parent its header has chosen.
    let chosen = merge_parent.map(|parent| Some(Some(parent.oid().to_owned())));
    let first_parent = chosen.as_ref().unwrap_or(first_parent);
    let action = match first_parent {
        Some(Some(parent)) => Ok(Action::Start(
            BranchRequest::new(pin(parent), pin(commit), BranchComparisonMode::MergeBase)
                .with_on(on.map(str::to_owned))
                .with_shape(Some(ReviewShape::new(ReviewPreset::Commit))),
        )),
        Some(None) => Err("it has no parent to compare with".to_owned()),
        // Its parent is not read yet (the branches' answer brings it), or the
        // read failed.
        None => Err(unknown.to_owned()),
    };
    let count = action.is_ok().then_some(1);
    let label = match merge_parent {
        Some(parent) => format!("This merge against parent {}", parent.position()),
        None => "This commit only".to_owned(),
    };
    MenuItem::new(ReviewPreset::Commit, label, action).counted(count)
}

/// The menu's width, in rems. It is fixed, so an answer that arrives while the
/// menu is open (a pull request, a branch name from outside) never moves the
/// items under the pointer, and a long name is cut in its row.
const MENU_WIDTH_REMS: f32 = 26.;

/// Fill `menu` with `entries`, with the rows telling `highlight` where the pointer goes.
fn fill_tracked(
    menu: PopupMenu,
    entries: &[Entry],
    view: &Entity<Proofread>,
    highlight: Option<&Highlight>,
) -> PopupMenu {
    entries.iter().fold(menu, |menu, entry| match entry {
        Entry::Separator => menu.separator(),
        Entry::Heading(words) => menu.item(heading(words)),
        Entry::Slot(words) => choice(
            menu,
            Row {
                id: "proofread-review-slot".to_owned(),
                part: "slot".to_owned(),
                label: words.clone(),
                // Held, so the first line is as tall as a pull request's.
                count: Some(HELD_LINE.to_owned()),
                note: Some(HELD_LINE.to_owned()),
            },
            &Err(String::new()),
            view,
            highlight,
        ),
        Entry::Note(words) => choice(
            menu,
            Row {
                id: "proofread-review-note".to_owned(),
                part: "note".to_owned(),
                label: words.clone(),
                count: None,
                note: None,
            },
            &Err(String::new()),
            view,
            highlight,
        ),
        Entry::Item(preset) => choice(
            menu,
            Row {
                id: preset.id(),
                part: preset.part(),
                label: preset.label.clone(),
                count: preset.count.clone(),
                note: match &preset.action {
                    Err(reason) => Some(reason.clone()),
                    Ok(_) => preset.note.clone(),
                },
            },
            &preset.action,
            view,
            highlight,
        ),
        Entry::Command(command) => choice(
            menu,
            Row {
                id: command.id(),
                part: format!("command/{}", command.part),
                label: command.label.clone(),
                count: command.key.clone(),
                note: command.action.as_ref().err().cloned(),
            },
            &command.action,
            view,
            highlight,
        ),
        Entry::Pull(pull) => choice(
            menu,
            Row {
                id: "proofread-review-preset/pull".to_owned(),
                part: "pull".to_owned(),
                label: format!("#{} {}", pull.number, one_line(&pull.title)),
                count: (!pull.provider.is_empty())
                    .then(|| format!("on {}", one_line(&pull.provider))),
                note: match &pull.note {
                    PullNote::Says(words) => Some(words.clone()),
                    // The second line is held while the difference is
                    // counted, so the answer does not push the rows below it.
                    PullNote::Reading => Some(COMPARING_WITH_LOCAL.to_owned()),
                    PullNote::None if pull.head.is_some() => Some(SAME_AS_LOCAL.to_owned()),
                    PullNote::None => Some(HELD_LINE.to_owned()),
                },
            },
            &Ok(Action::Pull(pull.url.clone())),
            view,
            highlight,
        ),
    })
}

/// The most characters of a name a menu row draws before it cuts the middle:
/// a branch name ends in what tells it apart, as well as starting in what
/// groups it.
const NAME_CHARS: usize = 34;

/// `text` cut in the middle to `chars` characters, with an ellipsis where the
/// middle was.
pub(super) fn middle(text: &str, chars: usize) -> String {
    let count = text.chars().count();
    if count <= chars {
        return text.to_owned();
    }
    let kept = chars.saturating_sub(1);
    let (head, tail) = (kept.div_ceil(2), kept / 2);
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}\u{2026}{end}")
}

/// A heading above one branch's items. It is not a choice. A long name is cut
/// in the middle, and shows whole in a tooltip.
fn heading(words: &str) -> PopupMenuItem {
    let name = words.to_owned();
    PopupMenuItem::element(move |window, cx| {
        let words = name.clone();
        let muted = cx.theme().muted_foreground;
        let shown = middle(&words, NAME_CHARS);
        let whole = words.clone();
        div()
            .id(gpui_kit::ElementId::Name(
                format!("proofread-review-heading/{words}").into(),
            ))
            .test_support()
            .aria_label(words.clone())
            .w(window.rem_size() * (MENU_WIDTH_REMS - 1.5))
            .truncate()
            .text_size(proofread_theme::SMALL)
            .text_color(muted)
            .when(shown != words, |this| {
                this.tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(whole.clone()).build(window, cx)
                })
            })
            .child(shown)
    })
    .accessibility_label(words.to_owned())
    .disabled(true)
}

/// What one menu row says.
struct Row {
    /// The row's element id.
    id: String,
    /// Its tail, for the ids of the count and the note: `commit`,
    /// `to-tip/topic`.
    part: String,
    label: String,
    /// In the trailing slot, muted.
    count: Option<String>,
    /// On a second muted line.
    note: Option<String>,
}

/// One choosable item: it does `action`, or is disabled when it cannot. A row
/// is a label that truncates, a muted count that does not, and a muted second
/// line.
fn choice(
    menu: PopupMenu,
    row: Row,
    action: &Result<Action, String>,
    view: &Entity<Proofread>,
    highlight: Option<&Highlight>,
) -> PopupMenu {
    let words = match &row.note {
        Some(note) if !note.is_empty() => format!("{}, {note}", row.label),
        _ => row.label.clone(),
    };
    let highlight = highlight.cloned();
    let item = PopupMenuItem::element({
        move |window, cx| {
            let muted = cx.theme().muted_foreground;
            // A long branch name is cut in the middle, and the whole label is
            // in the row's tooltip.
            let shown = middle(&row.label, NAME_CHARS + 12);
            let whole = row.label.clone();
            // The menu's width less its padding: the row's own text never
            // decides how wide the row is.
            let width = window.rem_size() * (MENU_WIDTH_REMS - 1.5);
            let first = div()
                .flex()
                .gap_3()
                .items_baseline()
                .justify_between()
                .child(div().flex_1().min_w_0().truncate().child(shown.clone()))
                .children(row.count.clone().map(|count| {
                    div()
                        .id(gpui_kit::ElementId::Name(
                            format!("proofread-review-count/{}", row.part).into(),
                        ))
                        .test_support()
                        .aria_label(count.clone())
                        .flex_shrink_0()
                        .text_size(proofread_theme::SMALL)
                        .text_color(muted)
                        .child(count)
                }));
            let tracked = highlight.clone();
            let row_id = row.id.clone();
            div()
                .id(gpui_kit::ElementId::Name(row.id.clone().into()))
                .on_hover(move |hovered, window, cx| {
                    if let Some(highlight) = &tracked {
                        highlight.hover(&row_id, *hovered, window, cx);
                    }
                })
                .role(Role::MenuItem)
                .test_support()
                .aria_label(row.label.clone())
                .when(shown != row.label, |this| {
                    this.tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(whole.clone()).build(window, cx)
                    })
                })
                .w(width)
                .child(first)
                .children(
                    row.note
                        .clone()
                        .filter(|note| !note.is_empty())
                        .map(|note| {
                            div()
                                .id(gpui_kit::ElementId::Name(
                                    format!("proofread-review-reason/{}", row.part).into(),
                                ))
                                .test_support()
                                .aria_label(note.clone())
                                .truncate()
                                .text_size(proofread_theme::SMALL)
                                .text_color(muted)
                                .child(note)
                        }),
                )
        }
    })
    .accessibility_label(words);
    let item = match action {
        Ok(action) => {
            let action = action.clone();
            let view = view.clone();
            item.on_click(move |_, window, cx| {
                let action = action.clone();
                view.update(cx, |this, cx| this.start_menu_review(action, window, cx));
            })
        }
        Err(_) => item.disabled(true),
    };
    menu.item(item)
}

/// The entries a menu is built from, asked for when it opens and again while
/// it waits for an answer.
type EntriesFor = Rc<dyn Fn(&mut App) -> Vec<Entry>>;

/// Fill `menu` from `entries_for`, and keep it up to date while it is open
/// and waits for an answer (the branches that hold the commit, the pull
/// request): the menu is rebuilt in place when the window changes, until
/// nothing more is awaited.
fn live_menu(
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    view: &Entity<Proofread>,
    entries_for: EntriesFor,
    target: Option<String>,
) -> PopupMenu {
    let generation = track_open(view, window, cx, target);
    // A menu opening asks again where the last look failed; the rebuilds
    // below never do, so a failure is not asked for in a loop.
    view.update(cx, |this, cx| this.forget_failed_pull(cx));
    let entries = entries_for(cx);
    let highlight = Highlight::new(&entries);
    highlight.owned_by(view, generation);
    watch_keys(&highlight, cx);
    // Whatever the pointer did as the menu opened, the default is what is
    // highlighted: the menu is filled again once it is up, which clears it.
    {
        let (highlight, view, entries_for) = (highlight.clone(), view.clone(), entries_for.clone());
        cx.defer_in(window, move |menu, window, cx| {
            let entries = entries_for(cx);
            highlight.entries(&entries);
            highlight.preview(cx);
            menu.rebuild(window, cx, |menu, window, _| {
                sized(
                    fill_tracked(menu, &entries, &view, Some(&highlight)),
                    window,
                )
            });
            highlight.apply(menu, window, cx);
        });
    }
    if waiting_for_answer(&entries) {
        let done = Rc::new(std::cell::Cell::new(false));
        let target = view.clone();
        let highlight = highlight.clone();
        cx.observe_in(view, window, move |menu, _, window, cx| {
            if done.get() {
                return;
            }
            let entries = entries_for(cx);
            done.set(!waiting_for_answer(&entries));
            highlight.entries(&entries);
            highlight.preview(cx);
            let view = target.clone();
            let tracked = highlight.clone();
            menu.rebuild(window, cx, move |menu, window, _| {
                sized(fill_tracked(menu, &entries, &view, Some(&tracked)), window)
            });
            // The rebuild clears the highlight: put it back where it was.
            highlight.apply(menu, window, cx);
        })
        .detach();
    }
    sized(
        fill_tracked(menu, entries.as_slice(), view, Some(&highlight)),
        window,
    )
}

/// The menu has one width, whatever its rows say.
fn sized(menu: PopupMenu, window: &Window) -> PopupMenu {
    let width = window.rem_size() * MENU_WIDTH_REMS;
    menu.min_w(width).max_w(width)
}

/// Where the highlight is, as far as the reviewer has moved it. The Kit
/// keeps its own selection private and clears it when a menu is rebuilt, so
/// this follows the pointer and the arrow keys to put it back: the first
/// item that can be chosen until the reviewer moves it (D1), so Enter starts
/// the most likely review.
#[derive(Clone)]
struct Highlight(Rc<std::cell::RefCell<HighlightState>>);

struct HighlightState {
    /// The ids of the rows that can be chosen, in order.
    ids: Vec<String>,
    /// The row highlighted; `None` after the pointer left it.
    at: Option<String>,
    /// Whether the reviewer has moved it from the default.
    moved: bool,
    /// Whether the keys being heard are the menu's own, putting the highlight
    /// back.
    pressing: bool,
    /// For each row that reviews a range of commits, its base and head.
    spans: HashMap<String, (String, String)>,
    /// The window and the menu this highlight belongs to, so the commits the
    /// highlighted row covers can be told to the history list.
    owner: Option<(Entity<Proofread>, u64)>,
}

impl Highlight {
    fn new(entries: &[Entry]) -> Self {
        let this = Self(Rc::new(std::cell::RefCell::new(HighlightState {
            ids: Vec::new(),
            at: None,
            moved: false,
            pressing: false,
            spans: HashMap::new(),
            owner: None,
        })));
        this.entries(entries);
        this
    }

    /// The rows the menu now has.
    fn entries(&self, entries: &[Entry]) {
        let mut state = self.0.borrow_mut();
        state.ids = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) => item.action.is_ok().then(|| item.id()),
                Entry::Pull(_) => Some("proofread-review-preset/pull".to_owned()),
                Entry::Command(command) => command.action.is_ok().then(|| command.id()),
                Entry::Note(_) | Entry::Slot(_) | Entry::Separator | Entry::Heading(_) => None,
            })
            .collect();
        state.spans = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) => match &item.action {
                    Ok(Action::Start(request)) => Some((
                        item.id(),
                        (
                            request.base().id().to_owned(),
                            request.head().id().to_owned(),
                        ),
                    )),
                    Ok(_) => item.span.clone().map(|span| (item.id(), span)),
                    Err(_) => None,
                },
                Entry::Pull(pull) => pull
                    .span
                    .clone()
                    .map(|span| ("proofread-review-preset/pull".to_owned(), span)),
                _ => None,
            })
            .collect();
        if !state.moved {
            state.at = state.ids.first().cloned();
        }
    }

    /// Say whose menu this is, once it has been opened.
    fn owned_by(&self, view: &Entity<Proofread>, generation: u64) {
        self.0.borrow_mut().owner = Some((view.clone(), generation));
    }

    /// The pointer entered or left the row `id`.
    fn hover(&self, id: &str, hovered: bool, window: &Window, cx: &mut App) {
        {
            let mut state = self.0.borrow_mut();
            if hovered {
                state.at = Some(id.to_owned());
                state.moved = true;
            } else if state.at.as_deref() == Some(id) && !window.last_input_was_keyboard() {
                state.at = None;
                state.moved = true;
            }
        }
        self.preview(cx);
    }

    /// Tell the history list which commits the highlighted row would review,
    /// so they take the range's tint while the row is highlighted.
    fn preview(&self, cx: &mut App) {
        let (owner, span) = {
            let state = self.0.borrow();
            let span = state
                .at
                .as_ref()
                .and_then(|id| state.spans.get(id))
                .cloned();
            (state.owner.clone(), span)
        };
        let Some((view, generation)) = owner else {
            return;
        };
        view.update(cx, |this, cx| {
            let covered = span.map_or_else(HashSet::new, |(base, head)| {
                covered(this.local.read(cx).history_entries(), &base, &head)
            });
            if let Some(open) = this
                .open_menu
                .as_mut()
                .filter(|open| open.generation == generation && open.preview != covered)
            {
                open.preview = covered;
                cx.notify();
            }
        });
    }

    /// An arrow key moved the highlight, as the Kit moves it: down and up,
    /// and round at the ends.
    fn key(&self, key: &str, cx: &mut App) {
        {
            self.move_by(key);
        }
        self.preview(cx);
    }

    fn move_by(&self, key: &str) {
        let mut state = self.0.borrow_mut();
        let count = state.ids.len();
        if state.pressing || count == 0 || !matches!(key, "up" | "down") {
            return;
        }
        let at = state
            .at
            .as_ref()
            .and_then(|id| state.ids.iter().position(|row| row == id));
        let next = match (key, at) {
            ("down", None) => 0,
            ("down", Some(at)) => (at + 1) % count,
            (_, None | Some(0)) => count - 1,
            (_, Some(at)) => at - 1,
        };
        state.at = state.ids.get(next).cloned();
        state.moved = true;
    }

    /// Highlight the row held, in a menu that has none, once the menu has
    /// been drawn: an action finds the menu's own node in the frame last
    /// drawn, and a menu that has just been built has none yet.
    fn apply(&self, menu: &PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) {
        let steps = {
            let state = self.0.borrow();
            state
                .at
                .as_ref()
                .and_then(|id| state.ids.iter().position(|row| row == id))
                .map_or(0, |at| at + 1)
        };
        let focus = gpui_kit::Focusable::focus_handle(menu, cx);
        let highlight = self.clone();
        // Twice deferred: any rebuild already queued has run by then, and
        // would clear what is highlighted here.
        cx.defer_in(window, move |_, window, cx| {
            window.defer(cx, move |window, cx| {
                // Only the menu that is up has the focus: a menu built for a
                // trigger that was not the one chosen must not move its
                // highlight.
                if !focus.is_focused(window) {
                    return;
                }
                // As keystrokes, not as actions: a key press makes the
                // window's last input the keyboard's, and the Kit then keeps
                // the highlight when the pointer, which lies over the menu
                // as it opens, leaves the row it is on.
                highlight.0.borrow_mut().pressing = true;
                for _ in 0..steps {
                    if let Some(down) =
                        proofread_keys::bound_key(&gpui_kit::base::actions::SelectDown, cx)
                    {
                        window.dispatch_keystroke(down, cx);
                    }
                }
                highlight.0.borrow_mut().pressing = false;
            });
        });
    }
}

/// Let `highlight` hear the arrow keys while the menu lives.
fn watch_keys(highlight: &Highlight, cx: &mut Context<PopupMenu>) {
    let highlight = highlight.clone();
    cx.observe_keystrokes(move |_, event, _, cx| {
        highlight.key(event.keystroke.key.as_str(), cx);
    })
    .detach();
}

/// A sidebar branch row's menu, kept up to date like a commit's while it waits
/// for an answer.
pub(super) fn branch_row_menu(
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    view: &Entity<Proofread>,
    commit: String,
    name: String,
) -> PopupMenu {
    let entries: EntriesFor = {
        let view = view.clone();
        Rc::new(move |cx: &mut App| {
            view.update(cx, |this, cx| this.branch_row_entries(&commit, &name, cx))
        })
    };
    live_menu(menu, window, cx, view, entries, None)
}

/// A button that opens the menu for `commit`, which is built when it opens.
pub(super) fn review_menu_button(commit: String, view: Entity<Proofread>) -> AnyElement {
    let entries: EntriesFor = {
        let view = view.clone();
        Rc::new(move |cx: &mut App| {
            view.update(cx, |this, cx| this.menu_entries(&commit, None, cx))
        })
    };
    Button::new("proofread-review-menu")
        .small()
        .outline()
        .flex_shrink_0()
        .label("Review")
        .dropdown_caret(true)
        .accessibility_label("Review this commit")
        .dropdown_menu(move |menu, window, cx| {
            live_menu(menu, window, cx, &view, entries.clone(), None)
        })
        .into_any_element()
}

/// The menus a history row opens for `commit`: its own from a right click,
/// the keyboard's Shift+F10, Enter and the menu key. A branch pill opens none:
/// its click reveals the branch.
///
/// Each is built when it opens, from what the window knows then, so a row that
/// is not the commit on screen asks for its branches as the pointer reaches it
/// and has them by the time it is asked. A selection (a range of rows) is
/// another argument of [`Self::menu_entries`]; the menus here are built
/// from it, not from the row alone.
pub(super) fn row_menus(
    view: &Entity<Proofread>,
    commit: &str,
    keyboard: &FocusHandle,
) -> RowMenus {
    RowMenus {
        row: {
            let view = view.clone();
            let commit = commit.to_owned();
            Rc::new(move |menu, window, cx| {
                let entries: EntriesFor = {
                    let (view, commit) = (view.clone(), commit.clone());
                    Rc::new(move |cx: &mut App| {
                        view.update(cx, |this, cx| this.menu_entries(&commit, None, cx))
                    })
                };
                live_menu(menu, window, cx, &view, entries, Some(commit.clone()))
            })
        },
        reveal: {
            let view = view.clone();
            Rc::new(move |name, cx| {
                view.update(cx, |this, cx| this.reveal_pill(name, cx));
            })
        },
        hover: {
            let view = view.clone();
            let commit = commit.to_owned();
            Rc::new(move |cx| {
                view.update(cx, |this, cx| this.prepare_review_menu(&commit, cx));
            })
        },
        keyboard: Some(keyboard.clone()),
    }
}

/// The menu that is open: whose row it is about, if a row's.
#[derive(Clone)]
pub(super) struct OpenMenu {
    generation: u64,
    /// The commit the menu is about, marked while it is open.
    pub(super) target: Option<String>,
    /// The full ids of the commits the highlighted item would review: the
    /// rows that take the range's tint while it is highlighted.
    pub(super) preview: HashSet<String>,
}

/// Note that `menu` is open for `target`, and that it is not once it
/// is dismissed: the window draws no tooltip meanwhile and marks the row.
pub(super) fn track_open(
    view: &Entity<Proofread>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    target: Option<String>,
) -> u64 {
    let generation = view.update(cx, |this, cx| {
        this.menu_generation += 1;
        let generation = this.menu_generation;
        this.open_menu = Some(OpenMenu {
            generation,
            target,
            preview: HashSet::new(),
        });
        cx.notify();
        generation
    });
    let view = view.clone();
    window
        .subscribe(
            &cx.entity(),
            cx,
            move |_, _: &gpui_kit::DismissEvent, _, cx| {
                view.update(cx, |this, cx| {
                    if this
                        .open_menu
                        .as_ref()
                        .is_some_and(|open| open.generation == generation)
                    {
                        this.open_menu = None;
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    generation
}

/// The commits a review from `base` to `head` holds, as far as the history
/// read shows them: what `head` reaches through its parents that `base`
/// does not. Read from the rows already loaded, never from the repository.
pub(super) fn covered(rows: &[HistoryEntry], base: &str, head: &str) -> HashSet<String> {
    let parents: HashMap<&str, &[String]> =
        rows.iter().map(|row| (row.oid(), row.parents())).collect();
    let reach = |from: &str, hidden: &HashSet<String>| {
        let mut seen = HashSet::new();
        let mut stack = vec![from.to_owned()];
        while let Some(oid) = stack.pop() {
            if hidden.contains(&oid) || !seen.insert(oid.clone()) {
                continue;
            }
            stack.extend(
                parents
                    .get(oid.as_str())
                    .into_iter()
                    .flat_map(|p| p.iter().cloned()),
            );
        }
        seen
    };
    let hidden = reach(base, &HashSet::new());
    reach(head, &hidden)
}

/// What was read about one commit, and what it was read from: a different
/// repository, commit or set of branches makes it stale.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HoldingKey {
    /// The repository the commit was looked up in, as its identity names it:
    /// the same path on another host is another repository, and its answer is
    /// its own.
    repository: String,
    path: std::path::PathBuf,
    commit: String,
    branches: Vec<RefTip>,
    default: Option<RefTip>,
}

impl HoldingKey {
    /// Whether this read is of `commit` in `repository`. A commit id says
    /// nothing about which repository answered for it, so a repository that
    /// is no longer open never lends its branches to the one that is.
    fn is_of(&self, repository: Option<&str>, commit: &str) -> bool {
        self.commit == commit && Some(self.repository.as_str()) == repository
    }
}

/// How many commits' reads are kept.
const HOLDING_KEPT: usize = 16;

/// How a pull request's head and the local tip differ: the commits each has
/// that the other lacks, `None` when the head is not in the local repository.
pub(super) enum PullAhead {
    Reading { _task: Task<()> },
    Known(Option<(usize, usize)>),
}

/// What one count of a pull request's head against a tip was read in: the same
/// commit ids in another repository are another repository's answer.
///
/// A commit id is unique but its presence is not: a repository reached over
/// ssh may have the pull request's head (`Known(Some(..))`) where the clone on
/// this machine does not (`Known(None)`), so a count read in one must never
/// answer for the other. The repository is its identity, `ssh://host/path` for
/// a repository on another host, so switching hosts never carries the last
/// host's miss — or its count — across.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PullAheadKey {
    /// The repository the count was read in, as its identity names it.
    repository: String,
    /// The pull request's head.
    head: String,
    /// The tip the head is compared with.
    tip: String,
}

impl PullAheadKey {
    /// The count of `head` against `tip` in `repository`.
    fn of(repository: &str, head: &str, tip: &str) -> Self {
        Self {
            repository: repository.to_owned(),
            head: head.to_owned(),
            tip: tip.to_owned(),
        }
    }
}

/// The first seven characters of a commit id.
fn short_id(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}

/// The read of which branches hold one commit.
pub(super) struct HoldingRead {
    key: HoldingKey,
    result: Option<Result<CommitHolding, String>>,
    task: Option<Task<()>>,
}

impl Proofread {
    /// Reveal the branch a pill names, as the sidebar's row does.
    pub(super) fn reveal_pill(&mut self, name: &str, cx: &mut Context<Self>) {
        let tip = self
            .local
            .read(cx)
            .ref_tips()
            .iter()
            .find(|tip| tip.name() == name)
            .cloned();
        if let Some(tip) = tip {
            self.reveal_from_sidebar(tip, cx);
        }
    }

    /// The branches that hold `commit` when each of them is hidden, so the
    /// graph does not show it. `None` when it is shown, or when no branch is
    /// known to hold it.
    pub(super) fn hiding_refs(&self, commit: &str, cx: &App) -> Option<Vec<String>> {
        let local = self.local.read(cx);
        let hidden = local.hidden_refs();
        let repository = local.summary().map(|summary| summary.id().as_str());
        let holding = self
            .holding
            .iter()
            .rev()
            .find(|read| read.key.is_of(repository, commit))?
            .result
            .as_ref()?
            .as_ref()
            .ok()?;
        let names: Vec<String> = holding
            .holders()
            .iter()
            .map(|held| held.name().to_owned())
            .collect();
        (!names.is_empty() && names.iter().all(|name| hidden.contains(name))).then_some(names)
    }

    /// The menu for `commit`, from the state as it is now.
    ///
    /// It needs only the commit's id, so a row of the history can ask for it
    /// before the commit has been described. Call
    /// [`Self::prepare_review_menu`] first so the branches are being read.
    pub(super) fn review_menu_state(&self, commit: &str, cx: &App) -> MenuState {
        let range = self
            .range_menu_item(cx)
            .filter(|(choice, _)| choice.holds(commit, self.local.read(cx).history_entries()))
            .map(|(_, item)| item);
        MenuState {
            range,
            ..self.review_menu_state_without_range(commit, cx)
        }
    }

    /// What the menu for `commit` depends on, leaving out the range.
    fn review_menu_state_without_range(&self, commit: &str, cx: &App) -> MenuState {
        let local = self.local.read(cx);
        let described = self
            .local_description
            .as_ref()
            .filter(|description| description.metadata().id() == commit)
            .map(|description| {
                description
                    .first_parent()
                    .map(|parent| parent.oid().to_owned())
            });
        let branch = |tip: &RefTip, fork: Option<String>, counts: Counts| Branch {
            name: tip.name().to_owned(),
            display: tip.display(),
            tip: tip.oid().to_owned(),
            fork,
            local: tip.kind() == RefKind::LocalBranch,
            counts,
        };
        let read = self
            .holding
            .iter()
            .rev()
            .find(|read| {
                read.key
                    .is_of(local.summary().map(|summary| summary.id().as_str()), commit)
            })
            .and_then(|read| Some((&read.key, read.result.as_ref()?)));
        let holding = read.map(|(key, result)| match result {
            Ok(holding) => Holding {
                first_parent: Some(holding.first_parent().map(str::to_owned)),
                on_default: holding.on_default(),
                branches: holding
                    .holders()
                    .iter()
                    .filter_map(|held| {
                        let tip = key.branches.iter().find(|tip| tip.name() == held.name())?;
                        Some(branch(
                            tip,
                            held.merge_base().map(str::to_owned),
                            Counts {
                                to_tip: held.to_tip(),
                                up_to_here: held.up_to_here(),
                                whole: held.whole(),
                            },
                        ))
                    })
                    .collect(),
            },
            // A read that failed leaves the commit's own item: no branch is
            // claimed for it, and no parent unless the commit is on screen.
            Err(_) => Holding {
                first_parent: described.clone(),
                on_default: false,
                branches: Vec::new(),
            },
        });
        let merge_parent = self
            .local_description
            .as_ref()
            .filter(|description| {
                description.metadata().id() == commit && description.parents().len() > 1
            })
            .and_then(|_| match self.band_state(cx) {
                LocalBandState::Ready(parent) | LocalBandState::Unavailable(parent) => parent,
                LocalBandState::Preparing(parent) => Some(parent),
            });
        MenuState {
            commit: commit.to_owned(),
            merge_parent,
            first_parent: described,
            range: None,
            pull: PullLook::Unasked,
            holding,
            inspected: self.revealed_ref().map(|tip| tip.name().to_owned()),
            checked_out: local
                .summary()
                .and_then(|summary| crate::local_git::checked_out_ref(summary.head())),
            since: self.all_since(cx),
            default: local.catalog().and_then(|catalog| {
                let name = catalog.default_branch()?;
                let tip = catalog.refs().iter().find(|tip| tip.name() == name)?;
                Some(branch(tip, None, Counts::default()))
            }),
            existing: self.existing_reviews(cx),
        }
    }

    /// The branch a review of commits up to `newest` is named on, by the
    /// rule the commit's own items follow: one branch, or none when several
    /// or none hold it, or the read of them failed. While they are being read
    /// it is not known yet: `Err` says so.
    pub(super) fn range_on(&self, newest: &str, cx: &App) -> Result<Option<String>, String> {
        let state = self.review_menu_state_without_range(newest, cx);
        let Some(holding) = state.holding else {
            let local = self.local.read(cx);
            let repository = local.summary().map(|summary| summary.id().as_str());
            let reading = self
                .holding
                .iter()
                .any(|read| read.result.is_none() && read.key.is_of(repository, newest));
            return if reading {
                Err(LOOKING_FOR_BRANCH.to_owned())
            } else {
                Ok(None)
            };
        };
        let chosen = chosen_branches(
            &holding.branches,
            state.inspected.as_deref(),
            state.checked_out.as_deref(),
        );
        Ok((chosen.len() == 1).then(|| chosen[0].display.clone()))
    }

    /// The entries of a sidebar branch row's menu: the branch's reviews, then
    /// its own commands (hide, check out, copy its name).
    pub(super) fn branch_row_entries(
        &mut self,
        commit: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Vec<Entry> {
        let mut entries = self.menu_entries(commit, Some(name), cx);
        let tip = self
            .local
            .read(cx)
            .ref_tips()
            .iter()
            .find(|tip| tip.name() == name)
            .cloned();
        let (hidden, remote) = {
            let opened = self.local.read(cx);
            (
                opened.hidden_refs().contains(name),
                // A repository on another host is read-only for now: its Check
                // out is shown with the reason instead of being choosable, the
                // same one the Check out branch command gives.
                // `LocalGit::checkout` refuses it too, so a stale menu can
                // never start one.
                opened.host().is_remote(),
            )
        };
        let display = tip
            .as_ref()
            .map_or_else(|| name.to_owned(), RefTip::display);
        let local = tip
            .as_ref()
            .is_some_and(|tip| tip.kind() == RefKind::LocalBranch);
        let checked_out = self.checked_out_ref(cx).as_deref() == Some(name);
        entries.push(Entry::Separator);
        entries.push(Entry::Command(BranchCommand {
            part: "hide",
            label: if hidden {
                "Show in graph"
            } else {
                "Hide from graph"
            }
            .to_owned(),
            key: proofread_keys::key_text(&crate::SidebarToggleEye, cx),
            action: Ok(Action::ToggleHidden(name.to_owned())),
        }));
        entries.push(Entry::Command(BranchCommand {
            part: "check-out",
            label: "Check out".to_owned(),
            key: None,
            action: if remote {
                Err(crate::host::CHECKOUT_NOT_REMOTE.to_owned())
            } else if !local {
                Err("Only a local branch can be checked out".to_owned())
            } else if checked_out {
                Err("It is already checked out".to_owned())
            } else {
                Ok(Action::CheckOut(name.to_owned()))
            },
        }));
        entries.push(Entry::Command(BranchCommand {
            part: "copy",
            label: "Copy branch name".to_owned(),
            key: None,
            action: Ok(Action::CopyName(display)),
        }));
        entries
    }

    /// The entries of the menu for `commit`, after making sure its branches
    /// are being read. With `only`, the menu is for that branch alone.
    pub(super) fn menu_entries(
        &mut self,
        commit: &str,
        only: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<Entry> {
        self.prepare_review_menu(commit, cx);
        let mut state = self.review_menu_state(commit, cx);
        if let Some(branch) = pull_branch(&state, only) {
            let head = head_name(branch).to_owned();
            let tip = branch.tip.clone();
            state.pull = self.pull_look(&head, cx);
            let provider = self.pull_provider_title(cx).unwrap_or_default();
            if let PullLook::Found(pull) = &mut state.pull {
                pull.note = self.pull_note(pull, &tip, cx);
                pull.provider = provider;
            }
        }
        review_items(&state, only)
    }

    /// What the menu says of a pull request whose head is not the local tip:
    /// how many commits each has that the other lacks, counted off the
    /// interface's thread and kept for the session, in the repository it was
    /// counted in.
    fn pull_note(&mut self, pull: &PullFound, tip: &str, cx: &mut Context<Self>) -> PullNote {
        let Some(head) = pull.head.as_deref().filter(|head| *head != tip) else {
            return PullNote::None;
        };
        let at = format!("#{} is at {}", pull.number, short_id(head));
        // The repository is read once, before the cache is asked: a count of
        // another repository is never the answer here, and neither is its
        // miss. Its host and path are chosen with it, once for this request.
        let (repository, path, host) = {
            let local = self.local.read(cx);
            let Some(summary) = local.summary() else {
                return PullNote::None;
            };
            (
                summary.id().as_str().to_owned(),
                summary.path().to_path_buf(),
                local.host().clone(),
            )
        };
        let key = PullAheadKey::of(&repository, head, tip);
        match self.pull_ahead.get(&key) {
            Some(PullAhead::Known(Some((ahead, behind)))) => {
                return PullNote::Says(match (ahead, behind) {
                    (0, 0) => return PullNote::None,
                    (1.., 0) => format!("{at}; local is {ahead} ahead"),
                    (0, 1..) => format!("{at}; local is {behind} behind"),
                    _ => format!(
                        "{at}; local and {head_short} have diverged",
                        head_short = short_id(head)
                    ),
                });
            }
            Some(PullAhead::Known(None)) => {
                return PullNote::Says(format!("{at}; local does not have it"));
            }
            Some(PullAhead::Reading { .. }) => return PullNote::Reading,
            None => {}
        }
        let asked = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let counts = cx
                .background_spawn({
                    let (head, tip) = (asked.head.clone(), asked.tip.clone());
                    async move {
                        let ahead = host.commits_between(&path, &head, &tip).ok()?;
                        let behind = host.commits_between(&path, &tip, &head).ok()?;
                        Some((ahead, behind))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                // The answer lands under the repository it was counted in, so
                // a read still in flight while the reviewer moves to another
                // repository never answers for that one.
                this.pull_ahead.insert(asked, PullAhead::Known(counts));
                cx.notify();
            })
            .ok();
        });
        self.pull_ahead
            .insert(key, PullAhead::Reading { _task: task });
        PullNote::Reading
    }

    /// The reviews of a whole branch against the default branch that are
    /// already started in the open repository, with where each stands.
    fn existing_reviews(&self, cx: &App) -> Vec<Existing> {
        let local = self.local.read(cx);
        let Some(default) = local
            .catalog()
            .and_then(|catalog| {
                let name = catalog.default_branch()?;
                catalog.refs().iter().find(|tip| tip.name() == name)
            })
            .map(RefTip::display)
        else {
            return Vec::new();
        };
        let repository = local
            .summary()
            .map(|summary| summary.id().as_str().to_owned());
        let mut found: Vec<(i64, Existing)> = Vec::new();
        for entry in self.review_entries(cx) {
            let SavedSubject::Branch(saved) = entry.known.review.subject() else {
                continue;
            };
            let whole = saved
                .shape
                .as_ref()
                .is_none_or(|shape| shape.preset == proofread_comparison::ReviewPreset::Branch);
            if Some(&saved.repository) != repository.as_ref()
                || !whole
                || saved.target.name() != default
                || entry.failure.is_some()
            {
                continue;
            }
            let status = match (entry.state.map(|state| state.words()), entry.findings()) {
                (Some(state), Some(findings)) => format!("{state} \u{b7} {findings}"),
                (Some(state), None) => state.to_owned(),
                (None, Some(findings)) => findings,
                (None, None) => "In progress".to_owned(),
            };
            found.push((
                entry.known.touched,
                Existing {
                    branch: saved.feature.name().to_owned(),
                    name: crate::review_index::name(&entry.known),
                    status,
                },
            ));
        }
        found.sort_by_key(|(touched, _)| std::cmp::Reverse(*touched));
        found.into_iter().map(|(_, existing)| existing).collect()
    }

    /// Whether the menu of the commit on screen would start the review
    /// **Continue review** returns to, with Enter: then the button adds
    /// nothing and is not shown.
    pub(super) fn menu_default_is_the_continued_review(&self, cx: &App) -> bool {
        let Some(entry) = self.continuing_review(cx) else {
            return false;
        };
        let Some(SelectedEntry::Local(description)) = self.selected_entry(cx) else {
            return false;
        };
        let state = self.review_menu_state(description.metadata().id(), cx);
        let first = review_items(&state, None)
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Item(item) => item.action.ok(),
                Entry::Pull(pull) => Some(Action::Pull(pull.url)),
                Entry::Note(_)
                | Entry::Slot(_)
                | Entry::Command(_)
                | Entry::Separator
                | Entry::Heading(_) => None,
            });
        let Some(Action::Branch(name)) = first else {
            return false;
        };
        let SavedSubject::Branch(saved) = entry.known.review.subject() else {
            return false;
        };
        self.local
            .read(cx)
            .catalog()
            .and_then(|catalog| catalog.refs().iter().find(|tip| tip.name() == name))
            .is_some_and(|tip| tip.display() == saved.feature.name())
    }

    /// Let go of a look for a pull request that failed, so the next menu asks
    /// again.
    fn forget_failed_pull(&mut self, cx: &mut Context<Self>) {
        let failed = self
            .extensions
            .read(cx)
            .forge_branch_pull()
            .is_some_and(|read| matches!(read.state(), ForgeBranchPull::Failed(_)));
        if failed {
            self.extensions
                .update(cx, |host, cx| host.forget_forge_branch_pull(cx));
        }
    }

    /// What is known of the open pull request whose head is `branch`, asking
    /// the repository's forge when it is not known and not being asked. The
    /// host keeps one look, so answers are kept here for the session, by
    /// provider, repository and branch.
    fn pull_look(&mut self, branch: &str, cx: &mut Context<Self>) -> PullLook {
        let Some((provider, repository)) = self.pull_target(cx) else {
            return PullLook::Unasked;
        };
        let key = (provider, repository, branch.to_owned());
        if let Some(known) = self.pull_answers.get(&key) {
            return known.clone();
        }
        let read = self.extensions.read(cx).forge_branch_pull().filter(|read| {
            read.provider() == key.0 && read.repository() == key.1 && read.branch() == key.2
        });
        let Some(read) = read else {
            let started = self.extensions.update(cx, |host, cx| {
                host.request_forge_branch_pull(&key.0, &key.1, &key.2, cx)
            });
            return if started {
                PullLook::Looking
            } else {
                PullLook::Unasked
            };
        };
        let answer = match read.state() {
            ForgeBranchPull::Loading => return PullLook::Looking,
            // A pull request is opened by its address, through whichever
            // provider opens that host: one that is not this repository's own
            // pull request `#number` is not offered.
            ForgeBranchPull::Loaded(found) => found
                .pull()
                .filter(|pull| pull_is_in(pull.url(), &key.1, pull.number()))
                .map(|pull| {
                    PullLook::Found(PullFound {
                        number: pull.number(),
                        title: pull.title().to_owned(),
                        url: pull.url().to_owned(),
                        head: found.head().map(str::to_owned),
                        note: PullNote::None,
                        provider: String::new(),
                        span: None,
                    })
                })
                .unwrap_or(PullLook::Missing),
            // A look that failed offers nothing and is not kept: the next
            // time a menu opens it asks again (see `live_menu`), so an
            // account connected meanwhile finds the pull request.
            ForgeBranchPull::Failed(_) => return PullLook::Missing,
        };
        self.pull_answers.insert(key, answer.clone());
        answer
    }

    /// Open the menu of the selected commit's row, from the keyboard: the
    /// keyboard goes into the row and the row's context menu is asked for as
    /// Shift+F10 asks for it. The row is the one the list drew for the
    /// selection, so a selection that is not on screen has no row to open,
    /// and the keyboard stays with the list.
    pub(super) fn open_review_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.row_menu_focus.is_rendered(window) {
            // No row holds the selection's menu: it scrolled away, or the
            // list follows a file, whose rows have none. The keyboard stays
            // with the list instead of going into a row that is not drawn.
            self.history_focus.focus(window, cx);
            return;
        }
        self.row_menu_focus.focus(window, cx);
        window.dispatch_action(Box::new(ShowContextMenu), cx);
    }

    /// The action the Review menu of the selected commit offers for `preset`,
    /// or why it offers none: the palette's Review commands start the same
    /// thing the menu's items do.
    fn review_preset_action(&self, preset: ReviewPreset, cx: &App) -> Result<Action, String> {
        if let Some(reason) = super::commands::needs_a_selected_commit(self, cx) {
            return Err(reason);
        }
        if preset == ReviewPreset::Range {
            return match self.range_menu_item(cx) {
                Some((_, item)) => item.action,
                None => Err("Select two or more commits first: Shift+Up or Shift+Down.".to_owned()),
            };
        }
        let Some(description) = self.local_description.as_ref() else {
            return Err("Select a commit in the history first.".to_owned());
        };
        let state = self.review_menu_state(description.metadata().id(), cx);
        if state.holding.is_none() && preset != ReviewPreset::Commit {
            return Err("Still looking for the branches that hold this commit.".to_owned());
        }
        let mut reason = None;
        for entry in review_items(&state, None) {
            match entry {
                Entry::Item(item) if item.kind == preset => match item.action {
                    Ok(action) => return Ok(action),
                    Err(why) => {
                        reason.get_or_insert(why);
                    }
                },
                Entry::Pull(pull) if preset == ReviewPreset::Branch => {
                    return Ok(Action::Pull(pull.url));
                }
                _ => {}
            }
        }
        Err(reason.unwrap_or_else(|| {
            match preset {
                ReviewPreset::Since => {
                    "No branch holding this commit has new commits since a review of it."
                }
                ReviewPreset::Branch => {
                    "The branch holding this commit has no other branch to compare against."
                }
                _ => "The commit's menu does not offer this review.",
            }
            .to_owned()
        }))
    }

    /// Why the palette cannot start the review `preset` now, when it cannot.
    pub(super) fn review_preset_unavailable(
        &self,
        preset: ReviewPreset,
        cx: &App,
    ) -> Option<String> {
        self.review_preset_action(preset, cx).err()
    }

    /// Start the review `preset` of the selected commit, as its menu item does.
    pub(super) fn run_review_preset(
        &mut self,
        preset: ReviewPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(action) = self.review_preset_action(preset, cx) {
            self.start_menu_review(action, window, cx);
        }
    }

    /// Start working out which branches hold `commit`, unless that is known
    /// or under way. The graph is read on the background executor; the menu
    /// shows the commit's own item meanwhile.
    pub(super) fn prepare_review_menu(&mut self, commit: &str, cx: &mut Context<Self>) {
        self.prepare_since(cx);
        let local = self.local.read(cx);
        let (Some(summary), Some(catalog)) = (local.summary(), local.catalog()) else {
            return;
        };
        let host = local.host().clone();
        let default = catalog
            .default_branch()
            .and_then(|name| catalog.refs().iter().find(|tip| tip.name() == name))
            .cloned();
        let key = HoldingKey {
            repository: summary.id().as_str().to_owned(),
            path: summary.path().to_path_buf(),
            commit: commit.to_owned(),
            branches: catalog
                .refs()
                .iter()
                .filter(|tip| {
                    matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking)
                        && !tip.name().ends_with("/HEAD")
                })
                .cloned()
                .collect(),
            default,
        };
        if self.holding.iter().any(|read| read.key == key) {
            return;
        }
        // A commit read again (the branches moved) replaces its old read; the
        // reads of the last few commits are kept, so pointing at other rows
        // does not lose the commit on screen's. A read of another repository
        // is let go: it can never answer for this one.
        self.holding
            .retain(|read| read.key.repository != key.repository || read.key.commit != key.commit);
        while self.holding.len() >= HOLDING_KEPT {
            self.holding.remove(0);
        }
        let asked = key.clone();
        let answered = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    host.read_commit_holding(
                        &asked.path,
                        &asked.commit,
                        &asked.branches,
                        asked.default.as_ref(),
                    )
                    .map_err(|problem| problem.message().to_owned())
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(read) = this.holding.iter_mut().find(|read| read.key == answered) {
                    read.result = Some(result);
                    read.task = None;
                    cx.notify();
                }
            })
            .ok();
        });
        self.holding.push(HoldingRead {
            key,
            result: None,
            task: Some(task),
        });
    }

    /// Carry out the item that was chosen.
    pub(super) fn start_menu_review(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A branch's own commands leave the review and the range alone.
        match action {
            Action::ToggleHidden(name) => self.toggle_branch_hidden(&name, cx),
            Action::CopyName(name) => {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(name));
            }
            Action::CheckOut(name) => {
                let tip = self
                    .local
                    .read(cx)
                    .ref_tips()
                    .iter()
                    .find(|tip| tip.name() == name)
                    .cloned();
                if let Some(tip) = tip {
                    self.choose_checkout(tip, cx);
                }
            }
            action => self.start_review_action(action, window, cx),
        }
    }

    fn start_review_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        // The rows that open another review keep the words in an open editor
        // first. A refusal leaves the menu's state, the selection, the review
        // being brought back and the focus as they were, and opens nothing.
        let refused = match &action {
            Action::Start(request) => !matches!(
                self.change_to_branch(request.clone(), None, window, cx),
                Ok(true)
            ),
            Action::Pull(address) => !self.submit_pull_request(address.clone(), window, cx),
            _ => false,
        };
        if refused {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        self.picker = None;
        self.range_anchor = None;
        self.leave_resume(cx);
        match action {
            Action::Start(_) | Action::Pull(_) => {}
            Action::ToggleHidden(_) | Action::CopyName(_) | Action::CheckOut(_) => {}
            Action::NewSince { branch, since } => self.review_new_since(&branch, since, window, cx),
            Action::Branch(name) => {
                let tip = self
                    .local
                    .read(cx)
                    .catalog()
                    .and_then(|catalog| catalog.refs().iter().find(|tip| tip.name() == name))
                    .cloned();
                if let Some(tip) = tip {
                    self.review_branch(tip, window, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long name is cut in its middle, where a branch name has the least to
    /// say, and keeps both its group and the end that tells it apart.
    #[test]
    fn a_long_name_is_cut_in_the_middle() {
        assert_eq!(middle("main", 10), "main");
        let cut = middle("claude/tidy-docs-and-make-the-readable-entry-point", 20);
        assert_eq!(cut.chars().count(), 20);
        assert!(cut.starts_with("claude/tid") && cut.ends_with("try-point"));
        assert!(cut.contains('\u{2026}'));
        // Characters, not bytes: no name is cut inside one.
        assert_eq!(middle("\u{202e}gnp.exe\u{202c}-xxxx", 8).chars().count(), 8);
    }

    /// A pull request's count is the repository's answer: a miss on this
    /// machine's clone is not a miss on the host, which may have the head.
    #[test]
    fn a_count_read_in_one_repository_is_not_reused_in_another() {
        let mut counts: HashMap<PullAheadKey, PullAhead> = HashMap::new();
        let head = "a".repeat(40);
        let tip = "b".repeat(40);
        let here = PullAheadKey::of("/srv/app/.git", &head, &tip);
        let on_the_host = PullAheadKey::of("ssh://dev/srv/app/.git", &head, &tip);
        assert_ne!(
            here, on_the_host,
            "the same path on another host is another"
        );
        // This machine's clone does not have the pull request's head at all.
        counts.insert(here.clone(), PullAhead::Known(None));
        assert!(matches!(counts.get(&here), Some(PullAhead::Known(None))));
        assert!(
            !counts.contains_key(&on_the_host),
            "the host's count is not yet read, so the miss is not reused there"
        );
        // The host has it, and its own count lands under its own key.
        counts.insert(on_the_host.clone(), PullAhead::Known(Some((3, 0))));
        assert!(matches!(
            counts.get(&on_the_host),
            Some(PullAhead::Known(Some((3, 0))))
        ));
        assert!(
            matches!(counts.get(&here), Some(PullAhead::Known(None))),
            "and neither answer borrows the other repository's"
        );
    }

    /// A failed read of a commit that is not on screen does not know its
    /// parent: the commit's own item does not claim it has none.
    #[test]
    fn a_failed_read_does_not_say_a_commit_has_no_parent() {
        let state = MenuState {
            commit: "c".repeat(40),
            first_parent: None,
            merge_parent: None,
            holding: Some(Holding {
                first_parent: None,
                on_default: false,
                branches: Vec::new(),
            }),
            inspected: None,
            checked_out: None,
            default: None,
            range: None,
            since: Vec::new(),
            pull: PullLook::Unasked,
            existing: Vec::new(),
        };
        let entries = review_items(&state, None);
        let Some(Entry::Item(item)) = entries.first() else {
            panic!("the commit's own item: {entries:?}");
        };
        assert_eq!(
            item.action.as_ref().err().map(String::as_str),
            Some("its parent could not be read")
        );
    }

    #[test]
    fn only_a_pull_request_at_the_repository_address_is_offered() {
        let repository = "https://github.com/octo/proofread";
        assert!(pull_is_in(
            "https://github.com/octo/proofread/pull/12",
            repository,
            12
        ));
        assert!(pull_is_in(
            "https://GitHub.com/Octo/Proofread/pull/12",
            repository,
            12
        ));
        for (url, number) in [
            ("https://github.com/octo/proofread/pull/13", 12),
            ("https://github.com/octo/elsewhere/pull/12", 12),
            ("https://evil.example/octo/proofread/pull/12", 12),
            ("https://github.com/octo/proofread.evil/pull/12", 12),
            ("http://github.com/octo/proofread/pull/12", 12),
            ("https://github.com/octo/proofread/../elsewhere/pull/12", 12),
            ("https://github.com/octo/proofread/pull/12?next=1", 12),
            ("https://github.com/octo/proofread/pull/12#12", 12),
            ("https://github.com/octo/proofread//12", 12),
            ("https://github.com/octo/proofread", 12),
        ] {
            assert!(!pull_is_in(url, repository, number), "{url}");
        }
    }

    fn branch(name: &str, local: bool) -> Branch {
        Branch {
            name: format!("refs/{}/{name}", if local { "heads" } else { "remotes" }),
            display: name.to_owned(),
            tip: "f".repeat(40),
            fork: Some("a".repeat(40)),
            local,
            counts: Counts::default(),
        }
    }

    fn names<'a>(chosen: &[&'a Branch]) -> Vec<&'a str> {
        chosen
            .iter()
            .map(|branch| branch.display.as_str())
            .collect()
    }

    #[test]
    fn the_branch_is_chosen_by_the_plans_order() {
        let branches = [
            branch("main", true),
            branch("topic", true),
            branch("origin/x", false),
        ];
        let pick = |inspected: Option<&str>, checked_out: Option<&str>| {
            names(&chosen_branches(&branches, inspected, checked_out))
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        // The ref last revealed comes first, then the checked-out branch.
        assert_eq!(
            pick(Some("refs/heads/topic"), Some("refs/heads/main")),
            ["topic"]
        );
        assert_eq!(pick(None, Some("refs/heads/main")), ["main"]);
        // A ref that does not hold the commit is no choice at all.
        assert_eq!(
            pick(Some("refs/tags/v1"), Some("refs/heads/gone")),
            ["main", "topic"],
            "several local branches: one section each, remote-tracking ones left out"
        );
        assert_eq!(
            names(&chosen_branches(&branches[2..], None, None)),
            ["origin/x"],
            "a remote-tracking branch only when no local one holds the commit"
        );
        assert_eq!(
            names(&chosen_branches(&branches[1..2], None, None)),
            ["topic"]
        );
    }
}
