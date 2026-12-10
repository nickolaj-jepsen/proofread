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

use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem, ShowContextMenu};
use proofread_comparison::{ReviewPreset, ReviewShape};
use proofread_git::{CommitHolding, RefKind, RefTip};
use proofread_ui_repositories::history::RowMenus;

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
}

/// What the branches say about a commit, once they are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Holding {
    /// The commit's first parent, `None` for a root commit.
    pub(super) first_parent: Option<String>,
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
}

/// What an item does when it is chosen.
#[derive(Clone, Debug)]
pub(super) enum Action {
    /// Start, or return to, the review of this request.
    Start(BranchRequest),
    /// Review the named branch against the default, as the review picker's
    /// "Other branches" row does.
    Branch(String),
}

/// One item of the menu: what it does, or why it cannot.
#[derive(Clone, Debug)]
pub(super) struct MenuItem {
    pub(super) kind: ReviewPreset,
    /// The branch whose section the item belongs to, when the menu has one
    /// section per branch.
    section: Option<String>,
    pub(super) label: String,
    pub(super) action: Result<Action, String>,
}

/// One entry of the menu.
#[derive(Clone, Debug)]
pub(super) enum Entry {
    Item(MenuItem),
    Separator,
    /// A line that is not a choice.
    Note(String),
}

impl MenuItem {
    /// An item that belongs to no branch's section.
    pub(super) fn new(kind: ReviewPreset, label: String, action: Result<Action, String>) -> Self {
        Self {
            kind,
            section: None,
            label,
            action,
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

    /// What the item says: its name, or its name and why it is unavailable.
    fn words(&self) -> String {
        match &self.action {
            Ok(_) => self.label.clone(),
            Err(reason) => format!("{}: {reason}", self.label),
        }
    }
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

/// The entries of the menu for a commit. With `only`, the menu is for that
/// branch alone (a branch pill): its items, and not the commit's own.
pub(super) fn review_items(state: &MenuState, only: Option<&str>) -> Vec<Entry> {
    let commit = &state.commit;
    let pin = |id: &str| PinnedRevision::new(id, id);
    let first_parent = state
        .first_parent
        .clone()
        .or_else(|| state.holding.as_ref().map(|held| held.first_parent.clone()));
    let shown_on = |branch: Option<&str>| branch.map(str::to_owned);
    let mut entries = Vec::new();
    // A range selected in the history is what the reviewer chose last: its
    // item leads the commit's own menu.
    if let (None, Some(range)) = (only, &state.range) {
        entries.push(Entry::Item(range.clone()));
        entries.push(Entry::Separator);
    }

    let Some(holding) = &state.holding else {
        // The branches are still being read: the commit's own item is already
        // right, the rest follow when the answer is in.
        entries.push(Entry::Item(alone(commit, &first_parent, None)));
        entries.push(Entry::Note("Looking for its branches…".to_owned()));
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
    } else {
        entries.push(Entry::Item(alone(commit, &first_parent, on)));
    }
    let several = sections.len() > 1;
    let default = state.default.as_ref();
    for (position, branch) in sections.iter().enumerate() {
        if only.is_none() || position > 0 {
            entries.push(Entry::Separator);
        }
        let section = section_of(several, branch);
        let on = shown_on(Some(&branch.display));
        let tip = PinnedRevision::new(branch.display.clone(), branch.tip.clone());
        let to_tip = first_parent
            .clone()
            .flatten()
            .map(|parent| {
                Action::Start(
                    BranchRequest::new(pin(&parent), tip.clone(), BranchComparisonMode::MergeBase)
                        .with_on(on.clone())
                        .with_shape(Some(ReviewShape::new(ReviewPreset::ToTip))),
                )
            })
            .ok_or_else(|| "it has no parent to compare with".to_owned());
        entries.push(Entry::Item(MenuItem {
            kind: ReviewPreset::ToTip,
            section: section.clone(),
            label: format!("From here to {}'s tip", branch.display),
            action: to_tip,
        }));
        // On the default branch there is nothing to compare it against.
        let Some(default) =
            default.filter(|default| !holding.on_default && default.name != branch.name)
        else {
            continue;
        };
        let up_to_here = branch
            .fork
            .as_deref()
            .map(|fork| {
                Action::Start(
                    BranchRequest::new(pin(fork), pin(commit), BranchComparisonMode::MergeBase)
                        .with_on(on.clone())
                        .with_shape(Some(ReviewShape::new(ReviewPreset::UpToHere))),
                )
            })
            .ok_or_else(|| {
                format!(
                    "{} shares no history with {}",
                    branch.display, default.display
                )
            });
        entries.push(Entry::Item(MenuItem {
            kind: ReviewPreset::UpToHere,
            section: section.clone(),
            label: format!("{} from where it forked, up to here", branch.display),
            action: up_to_here,
        }));
        entries.push(Entry::Item(MenuItem {
            kind: ReviewPreset::Branch,
            section,
            label: format!("All of {} into {}", branch.display, default.display),
            action: Ok(Action::Branch(branch.name.clone())),
        }));
        let since = state.since.iter().find(|since| since.branch == branch.name);
        if let Some(since) = since {
            entries.push(Entry::Item(since_item(
                since,
                branch,
                section_of(several, branch),
            )));
        }
    }
    entries
}

fn section_of(several: bool, branch: &Branch) -> Option<String> {
    several.then(|| branch.display.clone())
}

/// *New since your last review*: from the head of the last review with work to
/// the branch's tip. A branch that was rewritten has no "on top of" to read, so
/// its old head and its tip are compared as they are, tip to tip.
fn since_item(since: &Since, branch: &Branch, section: Option<String>) -> MenuItem {
    let (label, action) = if since.rewritten {
        let request = since_request(since, branch, BranchComparisonMode::TipToTip);
        (
            format!(
                "Changes since your last review ({} was rewritten)",
                branch.display
            ),
            Ok(Action::Start(request)),
        )
    } else if since.count == 0 {
        (
            "New since your last review".to_owned(),
            Err(format!(
                "Nothing new since your review on {}",
                since.reviewed_on
            )),
        )
    } else {
        let commits = if since.count == 1 {
            "commit"
        } else {
            "commits"
        };
        (
            format!("New since your last review ({} {commits})", since.count),
            Ok(Action::Start(since_request(
                since,
                branch,
                BranchComparisonMode::MergeBase,
            ))),
        )
    };
    MenuItem {
        kind: ReviewPreset::Since,
        section,
        label,
        action,
    }
}

fn since_request(since: &Since, branch: &Branch, mode: BranchComparisonMode) -> BranchRequest {
    BranchRequest::new(
        PinnedRevision::new(since.head.clone(), since.head.clone()),
        PinnedRevision::new(branch.display.clone(), since.tip.clone()),
        mode,
    )
    .with_on(Some(branch.display.clone()))
    .with_shape(Some(ReviewShape {
        preset: ReviewPreset::Since,
        oldest: None,
        reviewed_on: Some(since.reviewed_on.clone()),
    }))
}

/// *This commit alone*: its first parent to it, in merge-base mode.
fn alone(commit: &str, first_parent: &Option<Option<String>>, on: Option<&str>) -> MenuItem {
    let pin = |id: &str| PinnedRevision::new(id, id);
    let action = match first_parent {
        Some(Some(parent)) => Ok(Action::Start(
            BranchRequest::new(pin(parent), pin(commit), BranchComparisonMode::MergeBase)
                .with_on(on.map(str::to_owned))
                .with_shape(Some(ReviewShape::new(ReviewPreset::Commit))),
        )),
        Some(None) => Err("it has no parent to compare with".to_owned()),
        // Its parent is not read yet: the branches' answer brings it.
        None => Err("looking for its parent".to_owned()),
    };
    MenuItem {
        kind: ReviewPreset::Commit,
        section: None,
        label: "This commit alone".to_owned(),
        action,
    }
}

/// Fill `menu` with `entries`: the one place entries become menu items, for
/// the header's dropdown and for every context menu.
pub(super) fn fill_menu(menu: PopupMenu, entries: &[Entry], view: &Entity<Proofread>) -> PopupMenu {
    entries.iter().fold(menu, |menu, entry| match entry {
        Entry::Separator => menu.separator(),
        Entry::Note(words) => menu.item(PopupMenuItem::label(words.clone())),
        Entry::Item(preset) => {
            let id = preset.id();
            let words = preset.words();
            let item = PopupMenuItem::element({
                let words = words.clone();
                move |_, _| {
                    div()
                        .id(gpui_kit::ElementId::Name(id.clone().into()))
                        .role(Role::MenuItem)
                        .test_support()
                        .aria_label(words.clone())
                        .child(words.clone())
                }
            })
            .accessibility_label(words);
            let item = match &preset.action {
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
    })
}

/// A button that opens the menu for `entries`, which is built when it opens.
pub(super) fn review_menu_button(entries: Vec<Entry>, view: Entity<Proofread>) -> AnyElement {
    let entries = Rc::new(entries);
    Button::new("proofread-review-menu")
        .small()
        .outline()
        .flex_shrink_0()
        .label("Review")
        .dropdown_caret(true)
        .accessibility_label("Review this commit")
        .dropdown_menu(move |menu, _, _| fill_menu(menu, &entries, &view))
        .into_any_element()
}

/// The menus a history row opens for `commit`: its own from a right click,
/// the keyboard's Shift+F10, Enter and the menu key, and one per branch pill.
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
    pill_focus: Vec<(String, FocusHandle)>,
) -> RowMenus {
    let entries = {
        let view = view.clone();
        let commit = commit.to_owned();
        move |only: Option<&str>, cx: &mut App| {
            view.update(cx, |this, cx| this.menu_entries(&commit, only, cx))
        }
    };
    RowMenus {
        row: {
            let (view, entries) = (view.clone(), entries.clone());
            Rc::new(move |menu, _, cx| fill_menu(menu, &entries(None, cx), &view))
        },
        pill: {
            let view = view.clone();
            let entries = entries.clone();
            Rc::new(move |reference, menu, _, cx| {
                fill_menu(menu, &entries(Some(reference), cx), &view)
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
        pill_focus,
    }
}

fn is_branch(kind: RefKind) -> bool {
    matches!(kind, RefKind::LocalBranch | RefKind::RemoteTracking)
}

/// What was read about one commit, and what it was read from: a different
/// repository, commit or set of branches makes it stale.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HoldingKey {
    path: std::path::PathBuf,
    commit: String,
    branches: Vec<RefTip>,
    default: Option<RefTip>,
}

/// How many commits' reads are kept.
const HOLDING_KEPT: usize = 16;

/// The read of which branches hold one commit.
pub(super) struct HoldingRead {
    key: HoldingKey,
    result: Option<Result<CommitHolding, String>>,
    task: Option<Task<()>>,
}

impl Proofread {
    /// Make sure every branch pill of the history rows in `range` has a focus
    /// handle: a pill is redrawn every frame and its handle must not change.
    pub(super) fn keep_pill_focus(&mut self, range: std::ops::Range<usize>, cx: &mut App) {
        let wanted: Vec<(String, String)> = {
            let entries = self.local.read(cx).history_entries();
            range
                .filter_map(|index| entries.get(index))
                .flat_map(|entry| {
                    entry
                        .refs()
                        .iter()
                        .filter(|reference| is_branch(reference.kind()))
                        .map(|reference| (entry.oid().to_owned(), reference.name().to_owned()))
                })
                .collect()
        };
        for key in wanted {
            self.pill_focus
                .entry(key)
                .or_insert_with(|| cx.focus_handle());
        }
    }

    /// The focus handles of one history entry's branch pills, by reference.
    pub(super) fn pill_focus_of(
        &self,
        entry: &proofread_git::HistoryEntry,
    ) -> Vec<(String, FocusHandle)> {
        entry
            .refs()
            .iter()
            .filter(|reference| is_branch(reference.kind()))
            .filter_map(|reference| {
                let key = (entry.oid().to_owned(), reference.name().to_owned());
                Some((
                    reference.name().to_owned(),
                    self.pill_focus.get(&key)?.clone(),
                ))
            })
            .collect()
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
        let branch = |tip: &RefTip, fork: Option<String>| Branch {
            name: tip.name().to_owned(),
            display: tip.display(),
            tip: tip.oid().to_owned(),
            fork,
            local: tip.kind() == RefKind::LocalBranch,
        };
        let read = self
            .holding
            .iter()
            .rev()
            .find(|read| read.key.commit == commit)
            .and_then(|read| Some((&read.key, read.result.as_ref()?)));
        let holding = read.map(|(key, result)| match result {
            Ok(holding) => Holding {
                first_parent: holding.first_parent().map(str::to_owned),
                on_default: holding.on_default(),
                branches: holding
                    .holders()
                    .iter()
                    .filter_map(|held| {
                        let tip = key.branches.iter().find(|tip| tip.name() == held.name())?;
                        Some(branch(tip, held.merge_base().map(str::to_owned)))
                    })
                    .collect(),
            },
            // A read that failed leaves the commit's own item: no branch is
            // claimed for it.
            Err(_) => Holding {
                first_parent: described.clone().flatten(),
                on_default: false,
                branches: Vec::new(),
            },
        });
        MenuState {
            commit: commit.to_owned(),
            first_parent: described,
            range: None,
            holding,
            inspected: self.inspected_ref().map(|tip| tip.name().to_owned()),
            checked_out: local
                .summary()
                .and_then(|summary| crate::local_git::checked_out_ref(summary.head())),
            since: self.all_since(),
            default: local.catalog().and_then(|catalog| {
                let name = catalog.default_branch()?;
                let tip = catalog.refs().iter().find(|tip| tip.name() == name)?;
                Some(branch(tip, None))
            }),
        }
    }

    /// The branch a review of commits up to `newest` is named on, by the
    /// rule the commit's own items follow: one branch, or none while they are
    /// read or when several hold it.
    pub(super) fn range_on(&self, newest: &str, cx: &App) -> Option<String> {
        let state = self.review_menu_state_without_range(newest, cx);
        let holding = state.holding?;
        let chosen = chosen_branches(
            &holding.branches,
            state.inspected.as_deref(),
            state.checked_out.as_deref(),
        );
        (chosen.len() == 1).then(|| chosen[0].display.clone())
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
        review_items(&self.review_menu_state(commit, cx), only)
    }

    /// Open the menu of the selected commit's row, from the keyboard: the
    /// keyboard goes into the row and the row's context menu is asked for as
    /// Shift+F10 asks for it. The row is the one the list drew for the
    /// selection, so a selection that is not on screen has no row to open.
    pub(super) fn open_review_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.row_menu_focus.focus(window, cx);
        window.dispatch_action(Box::new(ShowContextMenu), cx);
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
        let default = catalog
            .default_branch()
            .and_then(|name| catalog.refs().iter().find(|tip| tip.name() == name))
            .cloned();
        let key = HoldingKey {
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
        // does not lose the commit on screen's.
        self.holding.retain(|read| read.key.commit != key.commit);
        while self.holding.len() >= HOLDING_KEPT {
            self.holding.remove(0);
        }
        let asked = key.clone();
        let answered = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    proofread_git::read_commit_holding(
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
        self.picker = None;
        self.range_anchor = None;
        self.leave_resume(cx);
        match action {
            Action::Start(request) => self.show_branch(request, cx),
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

    fn branch(name: &str, local: bool) -> Branch {
        Branch {
            name: format!("refs/{}/{name}", if local { "heads" } else { "remotes" }),
            display: name.to_owned(),
            tip: "f".repeat(40),
            fork: Some("a".repeat(40)),
            local,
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
