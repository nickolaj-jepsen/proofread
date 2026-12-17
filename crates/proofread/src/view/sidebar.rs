//! The repository sidebar: what the commit list shows, chosen from the
//! repository's own history, branches, remotes and worktrees.
//!
//! The sidebar navigates and filters; it does not scope. Choosing a branch row
//! reveals that ref's tip in the whole graph (the list keeps every commit it
//! read, paging on until the tip is loaded) and marks the row as the last
//! revealed; nothing here checks a branch out. Each branch, remote and section
//! has an eye: a hidden ref is not walked from, so only the commits that hidden
//! refs alone reach leave the graph. Revealing a hidden ref shows it again.
//! Reviews are found and started from the title bar's review picker, not here.
//!
//! The sections are Branches, Remotes (each opening to its branches), Tags and
//! Worktrees, each headed by its count. A branch named `claude/one` is listed
//! in a folder `claude/`, open until the reviewer closes it; closed folders are
//! saved with the repository, by prefix.
//!
//! An eye is named by its key: a full ref name, a section (`branches`,
//! `remotes`, `tags`) or a group prefix (`refs/remotes/origin/`,
//! `refs/heads/claude/`). Only refs are hidden
//! and saved, by full name; a group's eye is open while any ref in it is shown,
//! and toggling it hides or shows every ref in it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, ShowContextMenu};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use proofread_git::{HeadState, HiddenRefs, RefKind, RefTip};

use super::Proofread;
use crate::local_git::{self, LocalRepositoryState};
use crate::{SIDEBAR_KEY_CONTEXT, ToggleSidebar};
use proofread_ui_reader::WORKSPACE_KEY_CONTEXT;

/// The sidebar's stable element id: the region's name for later tests.
pub const SIDEBAR_ID: &str = "proofread-sidebar";

/// What the sidebar remembers while the window lives, and what it saves.
pub(super) struct SidebarState {
    /// Hidden by the reviewer, or by a review opening. Saved.
    pub(super) collapsed: bool,
    /// Whether the window was in its review view when the sidebar last followed
    /// it: the sidebar collapses when a review opens and comes back when the
    /// window returns to the repository, and in both views Ctrl+B is the
    /// reviewer's.
    pub(super) review_open: bool,
    /// Whether the repository view was narrower than
    /// [`crate::SIDEBAR_COLLAPSE_WIDTH`] when the sidebar last followed the
    /// window's width.
    narrow_window: bool,
    /// Hidden because the repository view became narrow, not by the reviewer:
    /// not saved, and shown again when the window widens or Ctrl+B asks.
    narrow_hidden: bool,
    /// The width the reviewer last chose, in rems, exactly as saved: a window
    /// too small for it leaves it alone, so a larger one brings it back.
    pub(super) saved_width_rem: Option<f32>,
    /// The width this window starts from, in rems.
    pub(super) width_rem: f32,
    /// Keyboard ownership of the sidebar.
    pub(super) focus: FocusHandle,
    /// The row the keyboard cursor is on, by id.
    cursor: Option<String>,
    /// The row or heading under the pointer, by id: its eye is drawn.
    hovered: Option<String>,
    /// Held by the cursor's branch row, so the menu key can put the keyboard
    /// in the row and open its Review menu there.
    menu_focus: FocusHandle,
    /// The remotes the reviewer opened to list their branches.
    opened_remotes: BTreeSet<String>,
    /// The folders the reviewer closed, by ref prefix, per repository identity.
    /// Folders start open, so what is kept is the exception.
    pub(super) closed_folders: BTreeMap<String, BTreeSet<String>>,
}

impl SidebarState {
    pub(super) fn new(focus: FocusHandle, menu_focus: FocusHandle) -> Self {
        Self {
            collapsed: false,
            review_open: false,
            narrow_window: false,
            narrow_hidden: false,
            saved_width_rem: None,
            width_rem: crate::SIDEBAR_INITIAL_WIDTH.0,
            focus,
            cursor: None,
            hovered: None,
            menu_focus,
            opened_remotes: BTreeSet::new(),
            closed_folders: BTreeMap::new(),
        }
    }
}

/// One eye: the refs it hides or shows, and whether they are shown.
#[derive(Clone)]
pub(super) struct Eye {
    /// The eye's key: a full ref name, a section, or a group prefix.
    pub(super) key: String,
    /// What the eye names in its label: "topic", "every branch".
    pub(super) names: String,
    /// The full names of the refs it hides or shows.
    pub(super) refs: Vec<String>,
    /// The ref prefix a group's eye hides as a whole (`refs/remotes/origin/`):
    /// what is saved is the prefix, not every name under it, and a ref made
    /// later under it starts hidden. None for one ref's own eye.
    pub(super) group: Option<String>,
    /// Whether any of them is shown.
    pub(super) open: bool,
    /// How many of them are hidden while others are shown: the eye is neither
    /// open nor closed, and a click shows them all.
    pub(super) mixed: Option<usize>,
}

impl Eye {
    fn new(
        key: impl Into<String>,
        names: impl Into<String>,
        refs: Vec<String>,
        hidden: &HiddenRefs,
    ) -> Self {
        let open = refs.iter().any(|name| !hidden.contains(name));
        let hidden_count = refs.iter().filter(|name| hidden.contains(name)).count();
        Self {
            key: key.into(),
            names: names.into(),
            refs,
            group: None,
            open,
            mixed: (open && hidden_count > 0).then_some(hidden_count),
        }
    }

    /// The same eye, hiding and showing everything under `prefix` as a group.
    fn group(mut self, prefix: impl Into<String>) -> Self {
        self.group = Some(prefix.into());
        self
    }

    fn label(&self) -> String {
        let shows = self.mixed.is_some() || !self.open;
        format!("{} {}", if shows { "Show" } else { "Hide" }, self.names)
    }

    /// Whether the eye is drawn without the pointer or the keyboard on its row:
    /// what is hidden, wholly or in part, can always be seen and undone.
    fn always_drawn(&self) -> bool {
        !self.open || self.mixed.is_some()
    }
}

/// A row that holds other rows.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Group {
    /// A remote, closed until opened.
    Remote(String),
    /// The branches under a slash (`refs/heads/claude/`), open until closed.
    Folder(String),
    /// The Tags section: its rows sit behind it, closed until opened.
    Tags,
}

/// What is kept in a repository's `closed_folders` to say the Tags section was
/// opened: it starts closed, so the saved exception is the open state.
const TAGS_OPEN_KEY: &str = "+refs/tags/";

impl Group {
    fn row_id(&self) -> String {
        match self {
            Self::Remote(remote) => format!("proofread-sidebar-remote/{remote}"),
            Self::Folder(prefix) => format!("proofread-sidebar-folder/{prefix}"),
            Self::Tags => "proofread-sidebar-section/tags".to_owned(),
        }
    }
}

/// The folder a local branch is listed in, as the ref prefix that names it
/// (`refs/heads/claude/`), with the branch's name inside it. None for a branch
/// with no slash in its name, and for every other kind of ref.
fn folder_of(ref_name: &str) -> Option<(&str, &str)> {
    let short = ref_name.strip_prefix("refs/heads/")?;
    let (folder, rest) = short.split_once('/')?;
    if folder.is_empty() || rest.is_empty() {
        return None;
    }
    let end = "refs/heads/".len() + folder.len() + 1;
    Some((&ref_name[..end], rest))
}

/// The shown remote-tracking branch that stands at the same commit as the
/// local branch `tip` and carries its name (`origin/topic` for `topic`).
fn shown_twin(tip: &RefTip, refs: &[RefTip], hidden: &HiddenRefs) -> Option<String> {
    let short = tip.name().strip_prefix("refs/heads/")?;
    refs.iter()
        .filter(|other| other.kind() == RefKind::RemoteTracking)
        .filter(|other| other.oid() == tip.oid() && !hidden.contains(other.name()))
        .find(|other| {
            other
                .name()
                .strip_prefix("refs/remotes/")
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(_, name)| name == short)
        })
        .map(RefTip::display)
}

/// What choosing a row does.
#[derive(Clone)]
pub(super) enum RowAction {
    /// Reveal one branch's tip in the graph, local or cached remote.
    Branch(RefTip),
    /// One of the repository's existing checkouts.
    Worktree { path: PathBuf, name: String },
    /// What one of those checkouts has not committed.
    Uncommitted(proofread_review::ComparisonId),
    /// Open or close a remote's list of branches, or a folder's.
    Group(Group),
}

#[derive(Clone)]
pub(super) struct Row {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) detail: Option<String>,
    pub(super) selected: bool,
    pub(super) indent: bool,
    /// The remote or folder this row is listed under.
    pub(super) parent: Option<Group>,
    pub(super) expanded: Option<bool>,
    pub(super) action: RowAction,
    /// A second line, for a row that says more than a name.
    pub(super) second_line: Option<String>,
    /// What the branch gained since the last review of it that holds work:
    /// "3 new".
    pub(super) new: Option<String>,
    /// Whether the row is drawn as a section heading that folds, as Tags is.
    pub(super) heading: bool,
    /// The row's eye, for a row whose refs can be hidden.
    pub(super) eye: Option<Eye>,
}

pub(super) enum Entry {
    /// A section: its name, how many it holds and its eye.
    Heading(&'static str, Option<usize>, Option<Eye>),
    Row(Row),
    Note(&'static str, String),
    /// Something being read: the words with the indicator beside them.
    Busy(&'static str, String),
}

impl Proofread {
    /// Whether the sidebar takes room in the layout. A window too small to keep
    /// it beside the other two regions gives it up without changing what the
    /// reviewer chose.
    pub(super) fn sidebar_shown(&self) -> bool {
        !self.sidebar.collapsed && !self.sidebar.narrow_hidden
    }

    /// Collapse the sidebar when the repository view becomes narrower than
    /// [`crate::SIDEBAR_COLLAPSE_WIDTH`], as a review does, so the diff keeps
    /// the room; show it again when the window widens. Only crossing the width
    /// does this: in between the sidebar is the reviewer's, and Ctrl+B is how.
    pub(super) fn follow_window_width(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = !self.sidebar.review_open
            && window.viewport_size().width
                < crate::SIDEBAR_COLLAPSE_WIDTH.to_pixels(window.rem_size());
        if narrow == self.sidebar.narrow_window {
            return;
        }
        self.sidebar.narrow_window = narrow;
        self.sidebar.narrow_hidden = narrow;
        // The keyboard must not stay in a region that is no longer drawn.
        if narrow && self.sidebar.focus.contains_focused(window, cx) {
            self.history_focus.focus(window, cx);
        }
    }

    /// The sidebar's width in this window, in pixels.
    pub(super) fn effective_sidebar_width(&self, window: &Window) -> Pixels {
        let rem = window.rem_size();
        let min = crate::SIDEBAR_MIN_WIDTH.to_pixels(rem);
        let room = window.viewport_size().width
            - crate::HISTORY_MIN_WIDTH.to_pixels(rem)
            - crate::DETAIL_MIN_WIDTH.to_pixels(rem);
        let wanted = rem * self.sidebar.width_rem;
        wanted.max(min).min(room.max(min))
    }

    /// The title bar's control for the sidebar: the same command as Ctrl+B, with
    /// its state in the icon and in its name.
    pub(super) fn render_sidebar_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let hidden = !self.sidebar_shown();
        let name = if hidden {
            "Show the repository sidebar"
        } else {
            "Hide the repository sidebar"
        };
        Button::new("proofread-sidebar-toggle")
            .icon(Icon::new(if hidden {
                IconName::PanelLeftOpen
            } else {
                IconName::PanelLeftClose
            }))
            .ghost()
            .flex_shrink_0()
            .accessibility_label(name)
            .tooltip_with_action(name, &ToggleSidebar, Some(WORKSPACE_KEY_CONTEXT))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.toggle_sidebar(window, cx);
            }))
            .into_any_element()
    }

    /// Record a sidebar width the reviewer dragged to.
    pub(super) fn commit_sidebar_width(
        &mut self,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let rem = window.rem_size().as_f32();
        let width_rem = width.as_f32() / rem;
        if rem <= 0. || !width_rem.is_finite() || width_rem <= 0. {
            return;
        }
        self.sidebar.saved_width_rem = Some(width_rem);
        self.sidebar.width_rem = width_rem;
        self.persist_workspace(cx);
    }

    /// Show or hide the sidebar, and remember which.
    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_shown() {
            self.sidebar.collapsed = true;
        } else {
            self.sidebar.collapsed = false;
            self.sidebar.narrow_hidden = false;
        }
        // The keyboard must not stay in a region that is no longer drawn.
        if self.sidebar.collapsed && self.sidebar.focus.contains_focused(window, cx) {
            self.history_focus.focus(window, cx);
        }
        self.persist_workspace(cx);
        cx.notify();
    }

    fn sidebar_entries(&self, cx: &gpui_kit::App) -> Vec<Entry> {
        let local = self.local.read(cx);
        let Some(summary) = local.summary() else {
            let note = match local.state() {
                LocalRepositoryState::Opening { .. } => Err("Opening the repository".to_owned()),
                _ => Ok("Open a repository to see its history, branches and worktrees.".to_owned()),
            };
            return vec![
                Entry::Heading("Repository", None, None),
                match note {
                    Ok(note) => Entry::Note("proofread-sidebar-note", note),
                    Err(busy) => Entry::Busy("proofread-sidebar-note", busy),
                },
            ];
        };
        let inspected: Option<String> = self
            .inspected_ref()
            .map(|tip| tip.name().to_owned())
            .or_else(|| local.target().map(str::to_owned));
        let checked_out = match summary.head() {
            HeadState::Branch { name } => Some(format!("refs/heads/{name}")),
            _ => None,
        };
        let hidden = local.hidden_refs();
        let mut entries = vec![Entry::Heading("Repository", None, None)];
        let Some(catalog) = local.catalog() else {
            entries.push(match local.catalog_problem() {
                Some(problem) => Entry::Note("proofread-sidebar-note", problem.to_owned()),
                None => Entry::Busy("proofread-sidebar-note", "Reading branches".to_owned()),
            });
            return entries;
        };

        let mut branches: Vec<&RefTip> = catalog
            .refs()
            .iter()
            .filter(|tip| tip.kind() == RefKind::LocalBranch)
            .collect();
        branches.sort_by_key(|tip| (Some(tip.name()) != checked_out.as_deref(), tip.name()));
        if !branches.is_empty() {
            entries.push(Entry::Heading(
                "Branches",
                Some(branches.len()),
                Some(
                    Eye::new(
                        "branches",
                        "every branch",
                        branches.iter().map(|tip| tip.name().to_owned()).collect(),
                        hidden,
                    )
                    .group("refs/heads/"),
                ),
            ));
        }
        let repository = summary.id().as_str();
        let closed = self.sidebar.closed_folders.get(repository);
        let mut folders: BTreeMap<&str, Vec<&RefTip>> = BTreeMap::new();
        for tip in branches {
            if let Some((folder, _)) = folder_of(tip.name()) {
                folders.entry(folder).or_default().push(tip);
                continue;
            }
            entries.push(Entry::Row(Row {
                id: format!("proofread-sidebar-ref/{}", tip.name()),
                label: tip.display(),
                detail: (Some(tip.name()) == checked_out.as_deref())
                    .then(|| "checked out".to_owned()),
                selected: inspected.as_deref() == Some(tip.name()),
                indent: false,
                parent: None,
                expanded: None,
                second_line: None,
                new: None,
                heading: false,
                eye: Some(Eye::new(
                    tip.name(),
                    tip.display(),
                    vec![tip.name().to_owned()],
                    hidden,
                )),
                action: RowAction::Branch(tip.clone()),
            }));
        }
        for (prefix, tips) in folders {
            let open = !closed.is_some_and(|closed| closed.contains(prefix));
            let name = prefix.strip_prefix("refs/heads/").unwrap_or(prefix);
            let group = Group::Folder(prefix.to_owned());
            entries.push(Entry::Row(Row {
                id: group.row_id(),
                label: name.to_owned(),
                detail: Some(tips.len().to_string()),
                selected: false,
                indent: false,
                parent: None,
                expanded: Some(open),
                second_line: None,
                new: None,
                heading: false,
                eye: Some(
                    Eye::new(
                        prefix,
                        name,
                        tips.iter().map(|tip| tip.name().to_owned()).collect(),
                        hidden,
                    )
                    .group(prefix),
                ),
                action: RowAction::Group(group.clone()),
            }));
            if !open {
                continue;
            }
            for tip in tips {
                entries.push(Entry::Row(Row {
                    id: format!("proofread-sidebar-ref/{}", tip.name()),
                    label: folder_of(tip.name())
                        .map_or_else(|| tip.display(), |(_, rest)| rest.to_owned()),
                    detail: (Some(tip.name()) == checked_out.as_deref())
                        .then(|| "checked out".to_owned()),
                    selected: inspected.as_deref() == Some(tip.name()),
                    indent: true,
                    parent: Some(group.clone()),
                    expanded: None,
                    second_line: None,
                    new: None,
                    heading: false,
                    eye: Some(Eye::new(
                        tip.name(),
                        tip.display(),
                        vec![tip.name().to_owned()],
                        hidden,
                    )),
                    action: RowAction::Branch(tip.clone()),
                }));
            }
        }

        let mut remotes: std::collections::BTreeMap<String, Vec<&RefTip>> = Default::default();
        for tip in catalog
            .refs()
            .iter()
            .filter(|tip| tip.kind() == RefKind::RemoteTracking)
        {
            let Some(rest) = tip.name().strip_prefix("refs/remotes/") else {
                continue;
            };
            let Some((remote, branch)) = rest.split_once('/') else {
                continue;
            };
            // `origin/HEAD` names the remote's default branch a second time.
            if branch == "HEAD" {
                continue;
            }
            remotes.entry(remote.to_owned()).or_default().push(tip);
        }
        if !remotes.is_empty() {
            entries.push(Entry::Heading(
                "Remotes",
                Some(remotes.len()),
                Some(
                    Eye::new(
                        "remotes",
                        "every remote",
                        remotes
                            .values()
                            .flatten()
                            .map(|tip| tip.name().to_owned())
                            .collect(),
                        hidden,
                    )
                    .group("refs/remotes/"),
                ),
            ));
        }
        for (remote, tips) in remotes {
            // The remote holding the chosen branch is open, so the selected row
            // is never hidden.
            let holds_choice = tips
                .iter()
                .any(|tip| inspected.as_deref() == Some(tip.name()));
            let open = holds_choice || self.sidebar.opened_remotes.contains(&remote);
            entries.push(Entry::Row(Row {
                id: Group::Remote(remote.clone()).row_id(),
                label: remote.clone(),
                detail: Some(tips.len().to_string()),
                selected: false,
                indent: false,
                parent: None,
                expanded: Some(open),
                second_line: None,
                new: None,
                heading: false,
                eye: Some(
                    Eye::new(
                        format!("refs/remotes/{remote}/"),
                        remote.clone(),
                        tips.iter().map(|tip| tip.name().to_owned()).collect(),
                        hidden,
                    )
                    .group(format!("refs/remotes/{remote}/")),
                ),
                action: RowAction::Group(Group::Remote(remote.clone())),
            }));
            if open {
                for tip in tips {
                    let name = tip.display();
                    entries.push(Entry::Row(Row {
                        id: format!("proofread-sidebar-ref/{}", tip.name()),
                        label: name
                            .strip_prefix(&format!("{remote}/"))
                            .unwrap_or(&name)
                            .to_owned(),
                        detail: None,
                        selected: inspected.as_deref() == Some(tip.name()),
                        indent: true,
                        parent: Some(Group::Remote(remote.clone())),
                        expanded: None,
                        second_line: None,
                        new: None,
                        heading: false,
                        eye: Some(Eye::new(
                            tip.name(),
                            name.clone(),
                            vec![tip.name().to_owned()],
                            hidden,
                        )),
                        action: RowAction::Branch(tip.clone()),
                    }));
                }
            }
        }

        let mut tags: Vec<&RefTip> = catalog.tags().iter().collect();
        tags.sort_by_key(|tip| tip.name());
        if !tags.is_empty() {
            // The tag holding the chosen ref is shown, so the selected row is
            // never hidden.
            let open = self.tags_open(repository)
                || tags
                    .iter()
                    .any(|tip| inspected.as_deref() == Some(tip.name()));
            entries.push(Entry::Row(Row {
                id: Group::Tags.row_id(),
                label: "Tags".to_owned(),
                detail: Some(tags.len().to_string()),
                selected: false,
                indent: false,
                parent: None,
                expanded: Some(open),
                second_line: None,
                new: None,
                heading: true,
                eye: Some(
                    Eye::new(
                        "tags",
                        "every tag",
                        tags.iter().map(|tip| tip.name().to_owned()).collect(),
                        hidden,
                    )
                    .group("refs/tags/"),
                ),
                action: RowAction::Group(Group::Tags),
            }));
            if open {
                for tip in tags {
                    entries.push(Entry::Row(Row {
                        id: format!("proofread-sidebar-ref/{}", tip.name()),
                        label: tip.display(),
                        detail: None,
                        selected: inspected.as_deref() == Some(tip.name()),
                        indent: true,
                        parent: Some(Group::Tags),
                        expanded: None,
                        second_line: None,
                        new: None,
                        heading: false,
                        eye: Some(Eye::new(
                            tip.name(),
                            tip.display(),
                            vec![tip.name().to_owned()],
                            hidden,
                        )),
                        action: RowAction::Branch(tip.clone()),
                    }));
                }
            }
        }

        if !catalog.worktrees().is_empty() {
            // A worktree's HEAD is its branch, whose own eye is under
            // Branches, or a detached HEAD, which is always walked.
            entries.push(Entry::Heading(
                "Worktrees",
                Some(catalog.worktrees().len()),
                None,
            ));
        }
        let checkouts = local.checkouts();
        for entry in catalog.worktrees() {
            let uncommitted = checkouts
                .iter()
                .find(|checkout| checkout.path() == entry.path());
            let current = entry.path() == summary.path();
            let detail = if let Some(problem) = entry.problem() {
                problem.to_owned()
            } else if current {
                "this window".to_owned()
            } else {
                entry
                    .head()
                    .map_or_else(|| "unavailable".to_owned(), local_git::head_label)
            };
            entries.push(Entry::Row(Row {
                id: format!("proofread-sidebar-worktree/{}", entry.name()),
                label: entry.name().to_owned(),
                detail: Some(detail),
                selected: current,
                indent: false,
                parent: None,
                expanded: None,
                second_line: None,
                new: None,
                heading: false,
                eye: None,
                action: RowAction::Worktree {
                    path: entry.path().to_path_buf(),
                    name: entry.name().to_owned(),
                },
            }));
            let Some(checkout) = uncommitted else {
                continue;
            };
            let said = match checkout.changes() {
                Ok(changes) if changes.is_empty() => continue,
                Ok(changes) => local_git::uncommitted::counts(changes),
                Err(problem) => format!("could not be read: {problem}"),
            };
            entries.push(Entry::Row(Row {
                id: format!("proofread-sidebar-uncommitted/{}", entry.name()),
                label: "Uncommitted changes".to_owned(),
                detail: None,
                selected: self.selected.as_ref() == Some(checkout.id()),
                indent: true,
                parent: None,
                expanded: None,
                second_line: Some(said),
                new: None,
                heading: false,
                eye: None,
                action: RowAction::Uncommitted(checkout.id().clone()),
            }));
        }
        for entry in &mut entries {
            if let Entry::Row(row) = entry
                && let RowAction::Branch(tip) = &row.action
            {
                // A hidden branch that a shown remote twin at the same commit
                // still walks from stays in the graph: the row says by what.
                if tip.kind() == RefKind::LocalBranch
                    && hidden.contains(tip.name())
                    && let Some(twin) = shown_twin(tip, catalog.refs(), hidden)
                {
                    row.second_line = Some(format!("shown by {twin}"));
                }
                // The note that a reveal turned its eye back on, on its row.
                if let Some((name, note)) = &self.eye_note
                    && name == tip.name()
                {
                    row.second_line = Some(note.clone());
                }
            }
        }
        for entry in &mut entries {
            if let Entry::Row(row) = entry
                && let RowAction::Branch(tip) = &row.action
                && matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking)
                && let Some(since) = self.since_of(tip.name(), cx)
                && since.count > 0
            {
                row.new = Some(format!("{} new", since.count));
            }
        }
        // A folder says what its branches gained, in all.
        let mut folder_sums: BTreeMap<String, usize> = BTreeMap::new();
        for entry in &entries {
            if let Entry::Row(row) = entry
                && let Some(parent @ Group::Folder(_)) = &row.parent
                && let RowAction::Branch(tip) = &row.action
                && let Some(since) = self.since_of(tip.name(), cx)
            {
                *folder_sums.entry(parent.row_id()).or_default() += since.count;
            }
        }
        for entry in &mut entries {
            if let Entry::Row(row) = entry
                && matches!(row.action, RowAction::Group(Group::Folder(_)))
                && let Some(sum) = folder_sums.get(&row.id).filter(|sum| **sum > 0)
            {
                row.new = Some(format!("{sum} new"));
            }
        }
        entries
    }

    /// The sidebar region, to be given its width by the layout.
    pub(super) fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let entries = self.sidebar_entries(cx);
        let has_keyboard = self.sidebar.focus.contains_focused(window, cx);
        let cursor = self.sidebar_cursor_id(&entries, cx);
        let head = self
            .local
            .read(cx)
            .summary()
            .map(|summary| local_git::head_label(summary.head()));
        // A branch review leaves the checkout where it was; the status says so,
        // so "branch main" is not read as the review's branch.
        let head = head.map(|label| {
            if self.review.branch.is_some() {
                format!("checked out {label}")
            } else {
                label
            }
        });

        let mut list = div()
            .id("proofread-sidebar-list")
            .role(Role::Tree)
            .test_support()
            .aria_label("Repository history")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_1();
        for entry in entries {
            list = match entry {
                Entry::Heading(title, count, eye) => {
                    let is_repository = title == "Repository";
                    let section_id = format!("proofread-sidebar-section/{}", title.to_lowercase());
                    let drawn = eye.as_ref().is_some_and(|eye| {
                        eye.always_drawn() || self.sidebar.hovered.as_deref() == Some(&section_id)
                    });
                    let eye = eye.map(|eye| self.render_eye(eye, drawn, cx));
                    // Branches sums what its branches gained, as a folder does.
                    let branches_new = (title == "Branches")
                        .then(|| self.updated_total(cx))
                        .filter(|total| *total > 0)
                        .map(|total| format!("{total} new"));
                    let hover_id = section_id.clone();
                    list.child(
                        div()
                            .id(section_id)
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                this.set_sidebar_hover(&hover_id, *hovered, cx)
                            }))
                            .role(Role::Heading)
                            .test_support()
                            .aria_label(match (count, &branches_new) {
                                (Some(count), Some(new)) => format!("{title} · {count} · {new}"),
                                (Some(count), None) => format!("{title} · {count}"),
                                (None, _) => title.to_owned(),
                            })
                            .flex()
                            .items_center()
                            .gap_2()
                            .mx_1()
                            .px_2()
                            .border_1()
                            .border_color(gpui_kit::transparent_black())
                            .pt_3()
                            .pb_1()
                            .text_size(proofread_theme::SMALL)
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(div().child(title))
                            .when_some(count, |this, count| {
                                this.child(div().font_normal().child(count.to_string()))
                            })
                            .when_some(branches_new, |this, new| {
                                this.child(div().font_normal().child(new))
                            })
                            .when(is_repository, |this| {
                                this.when_some(head.clone(), |this, head| {
                                    this.child(
                                        div()
                                            .id("proofread-repository-head")
                                            .role(Role::Status)
                                            .test_support()
                                            .aria_label(head.clone())
                                            .min_w_0()
                                            .truncate()
                                            .font_normal()
                                            .child(head.replacen("branch ", "", 1)),
                                    )
                                })
                            })
                            .when_some(eye, |this, eye| this.child(div().flex_1()).child(eye)),
                    )
                }
                Entry::Note(id, text) => list.child(
                    div()
                        .id(id)
                        .role(Role::Status)
                        .test_support()
                        .aria_label(text.clone())
                        .px_3()
                        .py_1()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(text),
                ),
                Entry::Busy(id, text) => {
                    list.child(super::loading::busy_line(id, text, cx).px_3().py_1())
                }
                Entry::Row(row) => {
                    let is_cursor = has_keyboard && cursor.as_deref() == Some(row.id.as_str());
                    list.child(self.render_sidebar_row(row, is_cursor, cx))
                }
            };
        }

        div()
            .id(SIDEBAR_ID)
            .role(Role::Region)
            .test_support()
            .aria_label("Repository sidebar")
            .track_focus(&self.sidebar.focus)
            .tab_stop(true)
            .key_context(SIDEBAR_KEY_CONTEXT)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.sidebar)
            .font_family(theme.font_family.clone())
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &crate::SidebarPrevious, window, cx| {
                this.move_sidebar_cursor(-1, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::SidebarNext, window, cx| {
                this.move_sidebar_cursor(1, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::SidebarFirst, window, cx| {
                this.move_sidebar_cursor(isize::MIN, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::SidebarLast, window, cx| {
                this.move_sidebar_cursor(isize::MAX, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::SidebarChoose, window, cx| {
                this.choose_sidebar_cursor(window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::SidebarExpand, _, cx| {
                this.open_sidebar_remote(true, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::SidebarCollapse, _, cx| {
                this.open_sidebar_remote(false, cx)
            }))
            .on_action(
                cx.listener(|this, _: &crate::SidebarToggleEye, _, cx| this.toggle_cursor_eye(cx)),
            )
            .on_action(cx.listener(|this, _: &crate::OpenReviewMenu, window, cx| {
                this.open_sidebar_menu(window, cx)
            }))
            .child(list)
            .into_any_element()
    }

    /// An eye. One that hides something is always drawn, so what is hidden can
    /// be seen and undone; one on a shown ref is drawn while its row has the
    /// pointer or the keyboard, and keeps its place in between. The row's own
    /// key (H) does the same from the keyboard.
    fn render_eye(&self, eye: Eye, drawn: bool, cx: &mut Context<Self>) -> AnyElement {
        let label = eye.label();
        let target = eye.clone();
        let toggled = match eye.mixed {
            Some(_) => gpui_kit::Toggled::Mixed,
            None if eye.open => gpui_kit::Toggled::True,
            None => gpui_kit::Toggled::False,
        };
        let tooltip = match eye.mixed {
            Some(hidden) => format!("{label} · {hidden} hidden"),
            None => label.clone(),
        };
        // The wrapper is the eye for assistive tools, since a Button can say
        // pressed or not but not mixed; the button inside is its look, its
        // tooltip and its click.
        div()
            .id(format!("proofread-sidebar-eye/{}", eye.key))
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_toggled(toggled)
            .flex_shrink_0()
            .when(!drawn, |this| this.invisible())
            .child(
                Button::new(format!("proofread-sidebar-eye-button/{}", eye.key))
                    .icon(Icon::new(if eye.open {
                        IconName::Eye
                    } else {
                        IconName::EyeOff
                    }))
                    .when_some(eye.mixed, |this, hidden| {
                        this.label(format!("{hidden} hidden"))
                    })
                    .xsmall()
                    .ghost()
                    .tab_stop(false)
                    .when(!drawn, |this| this.invisible())
                    .tooltip(tooltip)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        // The eye is not the row: it never reveals.
                        cx.stop_propagation();
                        this.toggle_eye(&target, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_sidebar_row(&self, row: Row, is_cursor: bool, cx: &mut Context<Self>) -> AnyElement {
        let shown = row.eye.as_ref().is_none_or(|eye| eye.open);
        let drawn = row.eye.as_ref().is_some_and(|eye| {
            eye.always_drawn()
                || is_cursor
                || self.sidebar.hovered.as_deref() == Some(row.id.as_str())
        });
        let eye = row.eye.clone().map(|eye| self.render_eye(eye, drawn, cx));
        let theme = cx.theme();
        let selected = row.selected;
        // Drawn under its worktree, the row need not name it; heard, it does.
        let name = match &row.action {
            RowAction::Uncommitted(id) => self
                .local
                .read(cx)
                .checkouts()
                .iter()
                .find(|checkout| checkout.id() == id)
                .map_or_else(|| row.label.clone(), |checkout| checkout.title()),
            _ => row.label.clone(),
        };
        let label = match (&row.detail, &row.second_line) {
            (Some(detail), _) => format!("{name} · {detail}"),
            (None, Some(second)) => format!("{name} · {second}"),
            (None, None) => name,
        };
        let label = match &row.new {
            Some(new) => format!("{label} · {new}"),
            None => label,
        };
        // A branch row opens its Review menu: the tip's own commit, restricted
        // to this branch's items.
        let menu = match &row.action {
            RowAction::Branch(tip)
                if matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking) =>
            {
                Some((tip.oid().to_owned(), tip.name().to_owned()))
            }
            _ => None,
        };
        if row.heading {
            return self.render_heading_row(row, label, is_cursor, drawn, cx);
        }
        let two_lines = row.second_line.is_some();
        let badge_of = match &row.action {
            RowAction::Branch(tip) if row.new.is_some() => Some(tip.name().to_owned()),
            _ => None,
        };
        let action = row.action.clone();
        let id = row.id.clone();
        let id_for_hover = row.id.clone();
        let menu_focus = self.sidebar.menu_focus.clone();
        let row = div()
            .id(row.id.clone())
            .role(Role::TreeItem)
            .test_support()
            .aria_label(label)
            .aria_selected(selected)
            .when_some(row.expanded, |this, open| this.aria_expanded(open))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .mx_1()
            .px_2()
            .when(!two_lines, |this| this.h_7())
            .when(two_lines, |this| this.min_h_7().py_1())
            .rounded(theme.radius)
            .border_1()
            .border_color(proofread_theme::focus_outline(is_cursor, theme))
            .when(row.indent, |this| this.pl_6())
            .text_color(if shown {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            // The sidebar names where the commit list is looking in text alone
            // (a semibold label): the one selection fill is the commit row's.
            .hover(|style| style.bg(theme.list_hover))
            .when_some(row.expanded, |this, open| {
                this.child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size_3()
                    .text_color(theme.muted_foreground),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_base()
                            .when(selected, |this| this.font_semibold())
                            .child(row.label),
                    )
                    .when_some(row.second_line, |this, second| {
                        this.child(
                            div()
                                .min_w_0()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(second),
                        )
                    }),
            )
            .when_some(row.detail, |this, detail| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .max_w_24()
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
            })
            .when_some(row.new, |this, new| match &badge_of {
                // A branch's count is a control: it opens what is new.
                Some(branch) => {
                    let branch = branch.clone();
                    this.child(
                        div()
                            .id(format!("proofread-sidebar-new/{branch}"))
                            .role(Role::Button)
                            .test_support()
                            .aria_label(new.clone())
                            .flex_shrink_0()
                            .px_1p5()
                            .rounded(theme.radius)
                            .bg(theme.secondary)
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.secondary_foreground)
                            .hover(|style| style.bg(theme.list_hover))
                            .child(new)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.review_whats_new_of(&branch, window, cx);
                            })),
                    )
                }
                None => this.child(
                    div()
                        .flex_shrink_0()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(new),
                ),
            })
            .children(eye)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.sidebar.cursor = Some(id.clone());
                this.apply_sidebar_action(&action, cx);
            }));
        let view = cx.entity();
        let hover_id = id_for_hover;
        let hover = (
            view.clone(),
            menu.as_ref().map(|(commit, _)| commit.clone()),
        );
        let row = row.on_hover(
            move |hovered: &bool, _: &mut Window, cx: &mut gpui_kit::App| {
                let (view, commit) = hover.clone();
                view.update(cx, |this, cx| {
                    this.set_sidebar_hover(&hover_id, *hovered, cx);
                    if let Some(commit) = commit.filter(|_| *hovered) {
                        this.prepare_review_menu(&commit, cx);
                    }
                });
            },
        );
        let Some((commit, name)) = menu else {
            return row.into_any_element();
        };
        row.when(is_cursor, |this| this.track_focus(&menu_focus))
            .context_menu(move |menu, window, cx| {
                super::review_menu::branch_row_menu(
                    menu,
                    window,
                    cx,
                    &view,
                    commit.clone(),
                    name.clone(),
                )
            })
            .into_any_element()
    }

    /// A row drawn as a section heading that folds (Tags): the same look,
    /// level and role as the headings above it, with its chevron after the
    /// count, and the row's click, cursor and eye.
    fn render_heading_row(
        &self,
        row: Row,
        label: String,
        is_cursor: bool,
        drawn: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let eye = row.eye.clone().map(|eye| self.render_eye(eye, drawn, cx));
        let theme = cx.theme();
        let (id, action) = (row.id.clone(), row.action.clone());
        let hover_id = row.id.clone();
        div()
            .id(row.id.clone())
            .role(Role::Heading)
            .test_support()
            .aria_label(label)
            .when_some(row.expanded, |this, open| this.aria_expanded(open))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_sidebar_hover(&hover_id, *hovered, cx)
            }))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .mx_1()
            .px_2()
            .pt_3()
            .pb_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(proofread_theme::focus_outline(is_cursor, theme))
            .text_size(proofread_theme::SMALL)
            .font_medium()
            .text_color(theme.muted_foreground)
            .child(div().child(row.label))
            .when_some(row.detail, |this, detail| {
                this.child(div().font_normal().child(detail))
            })
            .when_some(row.expanded, |this, open| {
                this.child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size_3(),
                )
            })
            .child(div().flex_1())
            .children(eye)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.sidebar.cursor = Some(id.clone());
                this.apply_sidebar_action(&action, cx);
            }))
            .into_any_element()
    }

    fn sidebar_rows(&self, cx: &gpui_kit::App) -> Vec<Row> {
        self.sidebar_entries(cx)
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Row(row) => Some(row),
                _ => None,
            })
            .collect()
    }

    /// The row the cursor is on: where the reviewer left it, else the row that
    /// is selected, else the first.
    fn sidebar_cursor_id(&self, entries: &[Entry], _cx: &gpui_kit::App) -> Option<String> {
        let rows = entries.iter().filter_map(|entry| match entry {
            Entry::Row(row) => Some(row),
            _ => None,
        });
        let kept = self
            .sidebar
            .cursor
            .as_ref()
            .filter(|id| rows.clone().any(|row| &row.id == *id));
        kept.cloned()
            .or_else(|| {
                rows.clone()
                    .find(|row| row.selected && !matches!(row.action, RowAction::Worktree { .. }))
                    .map(|row| row.id.clone())
            })
            .or_else(|| rows.clone().next().map(|row| row.id.clone()))
    }

    fn move_sidebar_cursor(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let rows = self.sidebar_rows(cx);
        if rows.is_empty() {
            return;
        }
        let entries = self.sidebar_entries(cx);
        let current = self
            .sidebar_cursor_id(&entries, cx)
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .unwrap_or(0);
        let next = match delta {
            isize::MIN => 0,
            isize::MAX => rows.len() - 1,
            delta => current.saturating_add_signed(delta).min(rows.len() - 1),
        };
        self.sidebar.cursor = Some(rows[next].id.clone());
        cx.notify();
    }

    fn choose_sidebar_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.sidebar_rows(cx);
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        if let Some(row) = rows.iter().find(|row| row.id == id) {
            // Enter on a branch with new commits reviews what is new, as its
            // badge does.
            if let (RowAction::Branch(tip), Some(_)) = (&row.action, &row.new) {
                let branch = tip.name().to_owned();
                if self.review_whats_new_of(&branch, window, cx) {
                    return;
                }
            }
            let action = row.action.clone();
            self.apply_sidebar_action(&action, cx);
        }
    }

    /// Open the Review menu of the branch under the cursor, from the keyboard:
    /// the keyboard goes into the row, which opens its context menu as
    /// Shift+F10 asks for it. Other rows have no menu.
    fn open_sidebar_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.sidebar_rows(cx);
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        let on_branch = rows.iter().any(|row| {
            row.id == id
                && matches!(&row.action, RowAction::Branch(tip)
                    if matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking))
        });
        if on_branch {
            self.sidebar.menu_focus.focus(window, cx);
            window.dispatch_action(Box::new(ShowContextMenu), cx);
        }
    }

    /// Right opens the remote or folder under the cursor and left closes it
    /// (or, on one of its branches, closes the one that holds it).
    fn open_sidebar_remote(&mut self, open: bool, cx: &mut Context<Self>) {
        let rows = self.sidebar_rows(cx);
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        let Some(row) = rows.iter().find(|row| row.id == id) else {
            return;
        };
        let group = match &row.action {
            RowAction::Group(group) => Some(group.clone()),
            RowAction::Branch(_) if row.indent && !open => row.parent.clone(),
            _ => None,
        };
        let Some(group) = group else {
            return;
        };
        // An inspected tag holds the Tags section open: Left cannot close it,
        // and does not forget that the reviewer opened it. It only goes up to
        // the heading.
        let held_open = !open && group == Group::Tags && self.tag_inspected(cx);
        if !held_open {
            self.set_group_open(&group, open, cx);
        }
        if !open {
            self.sidebar.cursor = Some(group.row_id());
        }
        cx.notify();
    }

    /// Whether the ref inspected is a tag, which holds the Tags section open.
    fn tag_inspected(&self, cx: &gpui_kit::App) -> bool {
        self.inspected_ref()
            .map(|tip| tip.name().to_owned())
            .or_else(|| self.local.read(cx).target().map(str::to_owned))
            .is_some_and(|name| name.starts_with("refs/tags/"))
    }

    /// Open or close a remote or a folder. A folder's state is saved.
    fn set_group_open(&mut self, group: &Group, open: bool, cx: &mut Context<Self>) {
        match group {
            Group::Remote(remote) => {
                if open {
                    self.sidebar.opened_remotes.insert(remote.clone());
                } else {
                    self.sidebar.opened_remotes.remove(remote);
                }
            }
            Group::Tags => {
                let Some(repository) = self
                    .local
                    .read(cx)
                    .summary()
                    .map(|summary| summary.id().as_str().to_owned())
                else {
                    return;
                };
                let kept = self.sidebar.closed_folders.entry(repository).or_default();
                let changed = if open {
                    kept.insert(TAGS_OPEN_KEY.to_owned())
                } else {
                    kept.remove(TAGS_OPEN_KEY)
                };
                self.sidebar
                    .closed_folders
                    .retain(|_, closed| !closed.is_empty());
                if changed {
                    self.persist_workspace(cx);
                }
            }
            Group::Folder(prefix) => {
                let Some(repository) = self
                    .local
                    .read(cx)
                    .summary()
                    .map(|summary| summary.id().as_str().to_owned())
                else {
                    return;
                };
                let closed = self.sidebar.closed_folders.entry(repository).or_default();
                let changed = if open {
                    closed.remove(prefix)
                } else {
                    closed.insert(prefix.clone())
                };
                self.sidebar
                    .closed_folders
                    .retain(|_, closed| !closed.is_empty());
                if changed {
                    self.persist_workspace(cx);
                }
            }
        }
    }

    /// Reveal a tip in the whole graph. Returning to the commits ends a branch
    /// review and a file's history, whose rows the graph does not hold.
    pub(super) fn reveal_from_sidebar(&mut self, tip: RefTip, cx: &mut Context<Self>) {
        // The review's words are kept before the history changes; a failure
        // leaves the review, its editor and the reason where they are.
        if self.drop_branch_review(cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        self.picker = None;
        self.leave_follow_scope();
        self.eye_note = None;
        // A hidden ref is shown again before it is revealed: its tip may not
        // be in the graph without it. The reveal waits for the re-read.
        let mut hidden = self.local.read(cx).hidden_refs().clone();
        let was_hidden = hidden.contains(tip.name());
        if was_hidden {
            let known: Vec<String> = self
                .local
                .read(cx)
                .ref_tips()
                .iter()
                .map(|tip| tip.name().to_owned())
                .collect();
            hidden.show_name(tip.name(), known.iter().map(String::as_str));
            self.set_hidden_refs(hidden, cx);
            self.eye_note = Some((tip.name().to_owned(), "showing again".to_owned()));
        }
        // The row chosen is marked even when it is the checked-out branch.
        self.sidebar_reveal = Some(tip.name().to_owned());
        // A scope chosen from the ref picker narrows the list: leave it, and
        // reveal once the whole graph is read again. The first page of that
        // read is what the pending tip waits for.
        if self.local.read(cx).target().is_some() {
            self.choose_ref(None, cx);
            if self.local.read(cx).target().is_none() {
                self.pending_ref_tip = Some(tip);
            }
            return;
        }
        if was_hidden {
            self.pending_head_reveal = false;
            self.pending_ref_tip = Some(tip);
            return;
        }
        self.inspect_ref_tip(tip, cx);
    }

    /// Note which row or heading has the pointer, so only its eye is drawn.
    fn set_sidebar_hover(&mut self, id: &str, hovered: bool, cx: &mut Context<Self>) {
        let now = hovered.then(|| id.to_owned());
        if (hovered || self.sidebar.hovered.as_deref() == Some(id)) && self.sidebar.hovered != now {
            self.sidebar.hovered = now;
            cx.notify();
        }
    }

    /// Show these hidden refs in the graph again.
    pub(super) fn show_refs(&mut self, refs: &[String], cx: &mut Context<Self>) {
        let mut hidden = self.local.read(cx).hidden_refs().clone();
        let known: Vec<String> = self
            .local
            .read(cx)
            .ref_tips()
            .iter()
            .map(|tip| tip.name().to_owned())
            .collect();
        for name in refs {
            hidden.show_name(name, known.iter().map(String::as_str));
        }
        self.eye_note = None;
        self.set_hidden_refs(hidden, cx);
        cx.notify();
    }

    /// Hide an eye's refs, or show them all again when some or all are hidden. A group
    /// eye records its prefix; one ref's eye records its name.
    pub(super) fn toggle_eye(&mut self, eye: &Eye, cx: &mut Context<Self>) {
        let mut hidden = self.local.read(cx).hidden_refs().clone();
        // A mixed eye shows what is hidden; one that is wholly open hides all.
        if eye.mixed.is_none() && eye.refs.iter().any(|name| !hidden.contains(name)) {
            match &eye.group {
                Some(prefix) => hidden.hide_prefix(prefix),
                None => eye.refs.iter().for_each(|name| hidden.hide_name(name)),
            }
        } else {
            let known: Vec<String> = self
                .local
                .read(cx)
                .ref_tips()
                .iter()
                .map(|tip| tip.name().to_owned())
                .collect();
            let known = known.iter().map(String::as_str);
            match &eye.group {
                Some(prefix) => hidden.show_prefix(prefix, known),
                None => {
                    let known: Vec<&str> = known.collect();
                    for name in &eye.refs {
                        hidden.show_name(name, known.iter().copied());
                    }
                }
            }
        }
        self.eye_note = None;
        self.set_hidden_refs(hidden, cx);
        cx.notify();
    }

    /// Turn every eye of the open repository back on.
    pub(super) fn show_every_ref(&mut self, cx: &mut Context<Self>) {
        self.eye_note = None;
        self.set_hidden_refs(HiddenRefs::new(), cx);
        cx.notify();
    }

    /// Hide exactly `hidden`, read the graph again and save it with the
    /// repository. A reveal still paging carries on in the new graph unless
    /// its own ref is now hidden: then it is given up, with its mark and the
    /// note that showed the ref again.
    fn set_hidden_refs(&mut self, hidden: HiddenRefs, cx: &mut Context<Self>) {
        if let Some(tip) = self
            .pending_ref_tip
            .take_if(|tip| hidden.contains(tip.name()))
        {
            if self.sidebar_reveal.as_deref() == Some(tip.name()) {
                self.sidebar_reveal = None;
            }
            self.eye_note = None;
        }
        self.local
            .update(cx, |local, cx| local.set_hidden_refs(hidden, cx));
        self.persist_workspace(cx);
    }

    /// Hide one ref from the graph, or show it again, as its eye does.
    pub(super) fn toggle_branch_hidden(&mut self, name: &str, cx: &mut Context<Self>) {
        let display = self
            .local
            .read(cx)
            .ref_tips()
            .iter()
            .find(|tip| tip.name() == name)
            .map_or_else(|| name.to_owned(), RefTip::display);
        let eye = Eye::new(
            name,
            display,
            vec![name.to_owned()],
            self.local.read(cx).hidden_refs(),
        );
        self.toggle_eye(&eye, cx);
    }

    /// The full name of the branch this window's checkout stands on.
    pub(super) fn checked_out_ref(&self, cx: &gpui_kit::App) -> Option<String> {
        match self.local.read(cx).summary()?.head() {
            HeadState::Branch { name } => Some(format!("refs/heads/{name}")),
            _ => None,
        }
    }

    /// The eye of the row under the keyboard cursor, toggled.
    fn toggle_cursor_eye(&mut self, cx: &mut Context<Self>) {
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        let eye = entries.into_iter().find_map(|entry| match entry {
            Entry::Row(row) if row.id == id => row.eye,
            _ => None,
        });
        if let Some(eye) = eye {
            self.toggle_eye(&eye, cx);
        }
    }

    /// The tip this window's checkout stands on: its branch's own tip, or the
    /// detached `HEAD`. None while the refs are not read.
    pub(super) fn head_tip(&self, cx: &gpui_kit::App) -> Option<RefTip> {
        let local = self.local.read(cx);
        let tips = local.ref_tips();
        match local.summary()?.head() {
            HeadState::Branch { name } => {
                let full = format!("refs/heads/{name}");
                tips.iter().find(|tip| tip.name() == full).cloned()
            }
            HeadState::Detached { .. } => {
                tips.iter().find(|tip| tip.kind() == RefKind::Head).cloned()
            }
            _ => None,
        }
    }

    /// Whether the reviewer opened the Tags section in this repository.
    fn tags_open(&self, repository: &str) -> bool {
        self.sidebar
            .closed_folders
            .get(repository)
            .is_some_and(|kept| kept.contains(TAGS_OPEN_KEY))
    }

    /// Whether a remote or folder shows its branches now.
    fn group_open(&self, group: &Group, cx: &gpui_kit::App) -> bool {
        match group {
            Group::Remote(remote) => self.sidebar.opened_remotes.contains(remote),
            Group::Tags => self
                .local
                .read(cx)
                .summary()
                .is_some_and(|summary| self.tags_open(summary.id().as_str())),
            Group::Folder(prefix) => self
                .local
                .read(cx)
                .summary()
                .and_then(|summary| self.sidebar.closed_folders.get(summary.id().as_str()))
                .is_none_or(|closed| !closed.contains(prefix)),
        }
    }

    fn apply_sidebar_action(&mut self, action: &RowAction, cx: &mut Context<Self>) {
        match action {
            RowAction::Branch(tip) => {
                self.reveal_from_sidebar(tip.clone(), cx);
            }
            RowAction::Worktree { path, name } => {
                let current = self
                    .local
                    .read(cx)
                    .summary()
                    .is_some_and(|s| s.path() == path.as_path());
                if !current {
                    self.choose_worktree(path.clone(), name.clone(), cx);
                } else if let Some(head) = self.head_tip(cx) {
                    // This window's own checkout: reveal where its HEAD is.
                    self.pending_head_reveal = false;
                    self.reveal_from_sidebar(head, cx);
                } else {
                    // The refs are being read again: reveal when they are back.
                    self.pending_head_reveal = true;
                }
            }
            RowAction::Uncommitted(id) => {
                // A checkout whose changes could not be read has none to show.
                if self.local.read(cx).dirty_checkout(id).is_some() {
                    self.leave_follow_scope();
                    self.select_comparison(id.clone(), cx);
                    self.reveal_selected_row(cx);
                }
            }
            RowAction::Group(group) => {
                let open = self.group_open(group, cx);
                self.set_group_open(group, !open, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::folder_of;

    #[test]
    fn only_a_local_branch_with_a_slash_is_listed_in_a_folder() {
        assert_eq!(folder_of("refs/heads/main"), None);
        assert_eq!(
            folder_of("refs/heads/claude/one"),
            Some(("refs/heads/claude/", "one"))
        );
        assert_eq!(
            folder_of("refs/heads/a/b/c"),
            Some(("refs/heads/a/", "b/c")),
            "a deeper name folds at its first slash"
        );
        assert_eq!(folder_of("refs/heads//x"), None);
        assert_eq!(folder_of("refs/heads/x/"), None);
        assert_eq!(folder_of("refs/remotes/origin/a/b"), None);
        assert_eq!(folder_of("refs/tags/v1/rc"), None);
    }
}
