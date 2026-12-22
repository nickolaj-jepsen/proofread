use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, ShowContextMenu};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
};
use gpui_kit::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ListAlignment, ListOffset, ListState, ParentElement as _, Pixels, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, list,
    prelude::FluentBuilder as _, px,
};
use proofread_git::{HeadState, HiddenRefs, RefKind, RefTip};

use super::Proofread;
use crate::local_git::{self, LocalRepositoryState};
use crate::{SIDEBAR_KEY_CONTEXT, ToggleSidebar};
use proofread_ui_reader::WORKSPACE_KEY_CONTEXT;

pub const SIDEBAR_ID: &str = "proofread-sidebar";

pub(super) struct SidebarState {
    pub(super) collapsed: bool,
    pub(super) review_open: bool,
    narrow_window: bool,
    narrow_hidden: bool,
    pub(super) saved_width_rem: Option<f32>,
    pub(super) width_rem: f32,
    pub(super) focus: FocusHandle,
    cursor: Option<String>,
    hovered: Option<String>,
    menu_focus: FocusHandle,
    opened_remotes: BTreeSet<String>,
    pub(super) closed_folders: BTreeMap<String, BTreeSet<String>>,
    list: ListState,
    listed: RefCell<Listed>,
    /// A menu asked for from the keyboard while its row was out of view: it
    /// opens from the row, so it waits until the row is drawn.
    menu_waits: Rc<Cell<bool>>,
}

/// What the list was last told it holds. The list draws only the entries in
/// view and keeps the heights of the others, so it has to hear of every change.
#[derive(Default)]
struct Listed {
    entries: Vec<EntryKey>,
    cursor: Option<usize>,
    rem: Pixels,
}

/// Which entry it is, and whether it has a second line, which makes it taller.
#[derive(Clone, PartialEq, Eq)]
struct EntryKey {
    id: String,
    two_lines: bool,
}

/// How far past the edges of the view entries are drawn.
const LIST_OVERDRAW: Pixels = px(128.); // house-lint: allow raw-px not seen, a few rows

impl Listed {
    /// Tells `list` of what changed since the last frame, keeping the entries in
    /// view where they are. The list takes an entry it has not measured for one
    /// without height, which a scroll would leap over, so it is told to measure
    /// what changed even out of view. The entry under the keyboard's cursor
    /// carries the focus its menu opens from, so the list draws it out of view
    /// too while it has that focus.
    fn follow(
        &mut self,
        list: &ListState,
        entries: Vec<EntryKey>,
        cursor: Option<usize>,
        menu_focus: &FocusHandle,
        rem: Pixels,
    ) {
        let changed = self.entries != entries || self.cursor != cursor || self.rem != rem;
        if self.entries != entries {
            let top = list.logical_scroll_top();
            let kept_top = self.top_among(&entries, top.item_ix);
            let same = |(old, new): &(&EntryKey, &EntryKey)| old == new;
            let head = self.entries.iter().zip(&entries).take_while(same).count();
            let tail = self.entries[head..]
                .iter()
                .rev()
                .zip(entries[head..].iter().rev())
                .take_while(same)
                .count();
            let handles = (head..entries.len() - tail)
                .map(|ix| (Some(ix) == cursor).then(|| menu_focus.clone()));
            list.splice_focusable(head..self.entries.len() - tail, handles);
            // The cursor's entry moves with the splice; below, both the entry
            // it was on and the one it is on are told again.
            self.cursor = self.cursor.and_then(|was| {
                let id = &self.entries.get(was)?.id;
                entries.iter().position(|key| &key.id == id)
            });
            self.entries = entries;
            if let Some(item_ix) = kept_top {
                list.scroll_to(ListOffset { item_ix, ..top });
            }
        }
        if self.cursor != cursor {
            let top = list.logical_scroll_top();
            for ix in [self.cursor, cursor].into_iter().flatten() {
                list.splice_focusable(
                    ix..ix + 1,
                    [(Some(ix) == cursor).then(|| menu_focus.clone())],
                );
            }
            list.scroll_to(top);
            self.cursor = cursor;
        }
        if self.rem != rem {
            list.remeasure();
            self.rem = rem;
        }
        if changed {
            let _ = list.clone().measure_all();
        }
    }

    /// Where the top of the view is among `entries`. An entry can be gone or
    /// have moved elsewhere, as a branch does when it is checked out, so this
    /// goes by the first one from the top down that has the same one after it.
    fn top_among(&self, entries: &[EntryKey], top: usize) -> Option<usize> {
        let id_at = |entries: &[EntryKey], ix: usize| entries.get(ix).map(|key| key.id.clone());
        (top..self.entries.len()).take(32).find_map(|ix| {
            let id = &self.entries[ix].id;
            let at = entries.iter().position(|key| &key.id == id)?;
            (id_at(&self.entries, ix + 1) == id_at(entries, at + 1))
                .then(|| at.saturating_sub(ix - top))
        })
    }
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
            list: ListState::new(0, ListAlignment::Top, LIST_OVERDRAW),
            listed: RefCell::default(),
            menu_waits: Rc::default(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Eye {
    pub(super) key: String,
    pub(super) names: String,
    pub(super) refs: Vec<String>,
    pub(super) group: Option<String>,
    pub(super) open: bool,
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

    fn group(mut self, prefix: impl Into<String>) -> Self {
        self.group = Some(prefix.into());
        self
    }

    fn label(&self) -> String {
        let shows = self.mixed.is_some() || !self.open;
        format!("{} {}", if shows { "Show" } else { "Hide" }, self.names)
    }

    fn always_drawn(&self) -> bool {
        !self.open || self.mixed.is_some()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Group {
    Remote(String),
    Folder(String),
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

fn folder_of(ref_name: &str) -> Option<(&str, &str)> {
    let short = ref_name.strip_prefix("refs/heads/")?;
    let (folder, rest) = short.split_once('/')?;
    if folder.is_empty() || rest.is_empty() {
        return None;
    }
    let end = "refs/heads/".len() + folder.len() + 1;
    Some((&ref_name[..end], rest))
}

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

#[derive(Clone)]
pub(super) enum RowAction {
    Branch(RefTip),
    Worktree { path: PathBuf, name: String },
    Uncommitted(proofread_review::ComparisonId),
    Group(Group),
}

#[derive(Clone)]
pub(super) struct Row {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) detail: Option<String>,
    pub(super) selected: bool,
    pub(super) indent: bool,
    pub(super) parent: Option<Group>,
    pub(super) expanded: Option<bool>,
    pub(super) action: RowAction,
    pub(super) second_line: Option<String>,
    pub(super) new: Option<String>,
    pub(super) heading: bool,
    pub(super) eye: Option<Eye>,
}

pub(super) enum Entry {
    Heading(&'static str, Option<usize>, Option<Eye>),
    Row(Row),
    Note(&'static str, String),
    Busy(&'static str, String),
}

impl Entry {
    fn key(&self) -> EntryKey {
        let (id, two_lines) = match self {
            Self::Heading(title, ..) => (heading_id(title), false),
            Self::Row(row) => (row.id.clone(), row.second_line.is_some()),
            Self::Note(id, _) | Self::Busy(id, _) => ((*id).to_owned(), false),
        };
        EntryKey { id, two_lines }
    }
}

fn heading_id(title: &str) -> String {
    format!("proofread-sidebar-section/{}", title.to_lowercase())
}

impl Proofread {
    pub(super) fn sidebar_shown(&self) -> bool {
        !self.sidebar.collapsed && !self.sidebar.narrow_hidden
    }

    pub(super) fn follow_window_width(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = !self.sidebar.review_open
            && window.viewport_size().width
                < crate::SIDEBAR_COLLAPSE_WIDTH.to_pixels(window.rem_size());
        if narrow == self.sidebar.narrow_window {
            return;
        }
        self.sidebar.narrow_window = narrow;
        self.sidebar.narrow_hidden = narrow;
        if narrow && self.sidebar.focus.contains_focused(window, cx) {
            self.history_focus.focus(window, cx);
        }
    }

    pub(super) fn effective_sidebar_width(&self, window: &Window) -> Pixels {
        let rem = window.rem_size();
        let min = crate::SIDEBAR_MIN_WIDTH.to_pixels(rem);
        let room = window.viewport_size().width
            - crate::HISTORY_MIN_WIDTH.to_pixels(rem)
            - crate::DETAIL_MIN_WIDTH.to_pixels(rem);
        let wanted = rem * self.sidebar.width_rem;
        wanted.max(min).min(room.max(min))
    }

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
        self.sidebar.saved_width_rem = Some(super::width_for_file(width_rem));
        self.sidebar.width_rem = width_rem;
        self.persist_workspace(cx);
    }

    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_shown() {
            self.sidebar.collapsed = true;
        } else {
            self.sidebar.collapsed = false;
            self.sidebar.narrow_hidden = false;
        }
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
        for name in catalog.remotes() {
            remotes.entry(name.clone()).or_default();
        }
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
            let tracked: Vec<String> = remotes
                .values()
                .flatten()
                .map(|tip| tip.name().to_owned())
                .collect();
            let eye = (!tracked.is_empty()).then(|| {
                Eye::new("remotes", "every remote", tracked, hidden).group("refs/remotes/")
            });
            entries.push(Entry::Heading("Remotes", Some(remotes.len()), eye));
        }
        for (remote, tips) in remotes {
            let has_tips = !tips.is_empty();
            let holds_choice = tips
                .iter()
                .any(|tip| inspected.as_deref() == Some(tip.name()));
            let open = has_tips && (holds_choice || self.sidebar.opened_remotes.contains(&remote));
            let eye = has_tips.then(|| {
                Eye::new(
                    format!("refs/remotes/{remote}/"),
                    remote.clone(),
                    tips.iter().map(|tip| tip.name().to_owned()).collect(),
                    hidden,
                )
                .group(format!("refs/remotes/{remote}/"))
            });
            entries.push(Entry::Row(Row {
                id: Group::Remote(remote.clone()).row_id(),
                label: remote.clone(),
                detail: Some(tips.len().to_string()),
                selected: false,
                indent: false,
                parent: None,
                expanded: has_tips.then_some(open),
                second_line: None,
                new: None,
                heading: false,
                eye,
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
                if tip.kind() == RefKind::LocalBranch
                    && hidden.contains(tip.name())
                    && let Some(twin) = shown_twin(tip, catalog.refs(), hidden)
                {
                    row.second_line = Some(format!("shown by {twin}"));
                }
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

    fn sidebar_head(&self, cx: &gpui_kit::App) -> Option<String> {
        let label = local_git::head_label(self.local.read(cx).summary()?.head());
        Some(if self.review.branch.is_some() {
            format!("checked out {label}")
        } else {
            label
        })
    }

    fn render_sidebar_entry(
        &self,
        entry: &Entry,
        is_cursor: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        match entry {
            Entry::Heading(title, count, eye) => {
                let (title, count) = (*title, *count);
                let is_repository = title == "Repository";
                let section_id = heading_id(title);
                let drawn = eye.as_ref().is_some_and(|eye| {
                    eye.always_drawn() || self.sidebar.hovered.as_deref() == Some(&section_id)
                });
                let eye = eye.clone().map(|eye| self.render_eye(eye, drawn, cx));
                let fetch = (title == "Remotes").then(|| {
                    let fetching = self.local.read(cx).fetch_in_flight();
                    Button::new("proofread-sidebar-fetch")
                        .xsmall()
                        .ghost()
                        .flex_shrink_0()
                        .tab_stop(false)
                        .disabled(fetching)
                        .icon(Icon::new(IconName::RefreshCw))
                        .accessibility_label(if fetching {
                            "Fetching remotes…"
                        } else {
                            "Fetch all remotes"
                        })
                        .tooltip_with_action(
                            "Fetch all remotes",
                            &crate::FetchRepository,
                            Some(WORKSPACE_KEY_CONTEXT),
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.fetch_repository(None, cx);
                        }))
                });
                let has_trailing = eye.is_some() || fetch.is_some();
                let branches_new = (title == "Branches")
                    .then(|| self.updated_total(cx))
                    .filter(|total| *total > 0)
                    .map(|total| format!("{total} new"));
                let hover_id = section_id.clone();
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
                    .px(proofread_theme::INSET_WITHIN)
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
                        this.when_some(self.sidebar_head(cx), |this, head| {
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
                    .when(has_trailing, |this| {
                        this.child(div().flex_1()).children(fetch).children(eye)
                    })
                    .into_any_element()
            }
            Entry::Note(id, text) => div()
                .id(*id)
                .role(Role::Status)
                .test_support()
                .aria_label(text.clone())
                .px(proofread_theme::INSET)
                .py_1()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(text.clone())
                .into_any_element(),
            Entry::Busy(id, text) => super::loading::busy_line(*id, text.clone(), cx)
                .px(proofread_theme::INSET)
                .py_1()
                .into_any_element(),
            Entry::Row(row) => self.render_sidebar_row(row.clone(), is_cursor, cx),
        }
    }

    pub(super) fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let entries = Rc::new(self.sidebar_entries(cx));
        // A row's menu focus is the sidebar's too, also while the row is out of
        // view and so not drawn inside it.
        let has_keyboard = self.sidebar.focus.contains_focused(window, cx)
            || self.sidebar.menu_focus.is_focused(window);
        let cursor = self.sidebar_cursor_id(&entries, cx);
        let cursor = cursor.and_then(|id| {
            entries
                .iter()
                .position(|entry| matches!(entry, Entry::Row(row) if row.id == id))
        });
        self.sidebar.listed.borrow_mut().follow(
            &self.sidebar.list,
            entries.iter().map(Entry::key).collect(),
            cursor,
            &self.sidebar.menu_focus,
            window.rem_size(),
        );
        let view = cx.entity();
        let menu_waits = self.sidebar.menu_waits.clone();
        let rows = list(self.sidebar.list.clone(), move |ix, window, cx| {
            let Some(entry) = entries.get(ix) else {
                return div().into_any_element();
            };
            let is_cursor = has_keyboard && cursor == Some(ix);
            if is_cursor && menu_waits.take() {
                window.defer(cx, |window, cx| {
                    window.dispatch_action(Box::new(ShowContextMenu), cx);
                });
            }
            // The list gives an entry its own root, which is only as wide as
            // its content unless it is told to fill the list.
            div()
                .flex()
                .flex_col()
                .w_full()
                .child(view.update(cx, |this, cx| {
                    this.render_sidebar_entry(entry, is_cursor, cx)
                }))
                .into_any_element()
        })
        .size_full()
        .py_1();
        let list = div()
            .id("proofread-sidebar-list")
            .role(Role::Tree)
            .test_support()
            .aria_label("Repository history")
            .flex_1()
            .min_h_0()
            .child(rows);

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
            .on_action(
                cx.listener(|this, _: &crate::SidebarToggleSearch, window, cx| {
                    this.toggle_cursor_search(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &crate::OpenReviewMenu, window, cx| {
                this.open_sidebar_menu(window, cx)
            }))
            .child(list)
            .into_any_element()
    }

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
                        cx.stop_propagation();
                        this.toggle_eye(&target, cx);
                    })),
            )
            .into_any_element()
    }

    /// The button that narrows the history's search to the commits on a branch
    /// or tag: it writes the `on:` term into the field and takes it out again.
    fn render_search_on(&self, tip: &RefTip, pointed: bool, cx: &mut Context<Self>) -> AnyElement {
        let pressed = self.searches_only_on(tip);
        let drawn = pressed || pointed;
        let label = format!(
            "{} {}",
            if pressed {
                "Stop searching only commits on"
            } else {
                "Search only commits on"
            },
            tip.display()
        );
        let target = tip.clone();
        div()
            .id(format!("proofread-sidebar-on/{}", tip.name()))
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_toggled(match pressed {
                true => gpui_kit::Toggled::True,
                false => gpui_kit::Toggled::False,
            })
            .flex_shrink_0()
            .when(!drawn, |this| this.invisible())
            .child(
                Button::new(format!("proofread-sidebar-on-button/{}", tip.name()))
                    .icon(Icon::new(IconName::Funnel))
                    .xsmall()
                    .ghost()
                    .selected(pressed)
                    .tab_stop(false)
                    .when(!drawn, |this| this.invisible())
                    .tooltip(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.toggle_search_on(&target, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn toggle_cursor_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        let tip = entries.into_iter().find_map(|entry| match entry {
            Entry::Row(Row {
                id: row,
                action: RowAction::Branch(tip),
                ..
            }) if row == id => Some(tip),
            _ => None,
        });
        if let Some(tip) = tip {
            self.toggle_search_on(&tip, window, cx);
        }
    }

    fn render_sidebar_row(&self, row: Row, is_cursor: bool, cx: &mut Context<Self>) -> AnyElement {
        let shown = row.eye.as_ref().is_none_or(|eye| eye.open);
        // A hidden ref has no commits in the history to search among.
        let search_on = match &row.action {
            RowAction::Branch(tip) if shown && !row.heading && self.history_is_searchable(cx) => {
                let pointed = is_cursor || self.sidebar.hovered.as_deref() == Some(row.id.as_str());
                Some(self.render_search_on(tip, pointed, cx))
            }
            _ => None,
        };
        let drawn = row.eye.as_ref().is_some_and(|eye| {
            eye.always_drawn()
                || is_cursor
                || self.sidebar.hovered.as_deref() == Some(row.id.as_str())
        });
        let eye = row.eye.clone().map(|eye| self.render_eye(eye, drawn, cx));
        let theme = cx.theme();
        let selected = row.selected;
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
        let menu = match &row.action {
            RowAction::Branch(tip)
                if matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking) =>
            {
                Some((tip.oid().to_owned(), tip.name().to_owned()))
            }
            _ => None,
        };
        let remote_menu = match &row.action {
            RowAction::Group(Group::Remote(remote)) => Some(remote.clone()),
            _ => None,
        };
        let fetch_remote = remote_menu.as_ref().and_then(|remote| {
            let fetching = self.local.read(cx).fetching_remote();
            let fetching_any = fetching.is_some();
            let fetching_this = fetching == Some(Some(remote.as_str()));
            let drawn = is_cursor
                || self.sidebar.hovered.as_deref() == Some(row.id.as_str())
                || fetching_this;
            if !drawn {
                return None;
            }
            let target = remote.clone();
            Some(
                div().flex_shrink_0().child(
                    Button::new(format!("proofread-sidebar-fetch-remote/{remote}"))
                        .xsmall()
                        .ghost()
                        .tab_stop(false)
                        .disabled(fetching_any)
                        .icon(Icon::new(IconName::RefreshCw))
                        .accessibility_label(if fetching_this {
                            format!("Fetching {remote}…")
                        } else {
                            format!("Fetch {remote}")
                        })
                        .tooltip(format!("Fetch {remote}"))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.fetch_repository(Some(target.clone()), cx);
                        })),
                ),
            )
        });
        let uncommitted = match &row.action {
            RowAction::Uncommitted(id) => Some(id.clone()),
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
            .px(proofread_theme::INSET_WITHIN)
            .when(!two_lines, |this| this.h_8())
            .when(two_lines, |this| this.min_h_8().py_1())
            .rounded(theme.radius)
            .border_1()
            .border_color(proofread_theme::focus_outline(is_cursor, theme))
            .when(row.indent, |this| this.pl_6())
            .text_color(if shown {
                theme.foreground
            } else {
                theme.muted_foreground
            })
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
                            .text_size(proofread_theme::BODY)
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
            .children(fetch_remote)
            .children(search_on)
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
        if let Some(id) = uncommitted {
            return row
                .when(is_cursor, |this| this.track_focus(&menu_focus))
                .context_menu(move |menu, window, cx| {
                    super::review_menu::uncommitted_row_menu(
                        menu,
                        window,
                        cx,
                        &view,
                        id.clone(),
                        None,
                    )
                })
                .into_any_element();
        }
        if let Some(remote) = remote_menu {
            return row
                .when(is_cursor, |this| this.track_focus(&menu_focus))
                .context_menu(move |menu, window, cx| {
                    super::review_menu::remote_row_menu(menu, window, cx, &view, remote.clone())
                })
                .into_any_element();
        }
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
            .px(proofread_theme::INSET_WITHIN)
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
        self.reveal_sidebar_cursor(&entries);
        cx.notify();
    }

    fn reveal_sidebar_cursor(&self, entries: &[Entry]) {
        let at = entries.iter().position(|entry| {
            matches!(entry, Entry::Row(row) if Some(&row.id) == self.sidebar.cursor.as_ref())
        });
        if let Some(at) = at {
            self.sidebar.list.scroll_to_reveal_item(at);
        }
    }

    fn choose_sidebar_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.sidebar_rows(cx);
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        if let Some(row) = rows.iter().find(|row| row.id == id) {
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

    fn open_sidebar_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.sidebar_rows(cx);
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        let has_menu = rows.iter().any(|row| {
            row.id == id
                && match &row.action {
                    RowAction::Branch(tip) => {
                        matches!(tip.kind(), RefKind::LocalBranch | RefKind::RemoteTracking)
                    }
                    RowAction::Uncommitted(_) => true,
                    RowAction::Group(Group::Remote(_)) => true,
                    RowAction::Worktree { .. } | RowAction::Group(_) => false,
                }
        });
        if has_menu {
            self.sidebar.menu_focus.focus(window, cx);
            let at = entries
                .iter()
                .position(|entry| matches!(entry, Entry::Row(row) if row.id == id));
            let list = &self.sidebar.list;
            // The list leaves its own padding out of an entry's bounds.
            let padding = gpui_kit::rems(0.25).to_pixels(window.rem_size());
            let view = list.viewport_bounds();
            let drawn = at
                .and_then(|at| list.bounds_for_item(at))
                .is_some_and(|row| {
                    row.top() >= view.top() && row.bottom() + padding <= view.bottom()
                });
            if drawn {
                window.dispatch_action(Box::new(ShowContextMenu), cx);
                return;
            }
            // The menu opens from the row, which is drawn once it is in view.
            if let Some(at) = at {
                list.scroll_to_reveal_item(at);
            }
            self.sidebar.menu_waits.set(true);
            cx.notify();
        }
    }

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
        let held_open = !open && group == Group::Tags && self.tag_inspected(cx);
        if !held_open {
            self.set_group_open(&group, open, cx);
        }
        if !open {
            self.sidebar.cursor = Some(group.row_id());
            self.reveal_sidebar_cursor(&entries);
        }
        cx.notify();
    }

    fn tag_inspected(&self, cx: &gpui_kit::App) -> bool {
        self.inspected_ref()
            .map(|tip| tip.name().to_owned())
            .or_else(|| self.local.read(cx).target().map(str::to_owned))
            .is_some_and(|name| name.starts_with("refs/tags/"))
    }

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

    pub(super) fn reveal_from_sidebar(&mut self, tip: RefTip, cx: &mut Context<Self>) {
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
        self.sidebar_reveal = Some(tip.name().to_owned());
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

    fn set_sidebar_hover(&mut self, id: &str, hovered: bool, cx: &mut Context<Self>) {
        let now = hovered.then(|| id.to_owned());
        if (hovered || self.sidebar.hovered.as_deref() == Some(id)) && self.sidebar.hovered != now {
            self.sidebar.hovered = now;
            cx.notify();
        }
    }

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

    pub(super) fn show_every_ref(&mut self, cx: &mut Context<Self>) {
        self.eye_note = None;
        self.set_hidden_refs(HiddenRefs::new(), cx);
        cx.notify();
    }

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

    pub(super) fn checked_out_ref(&self, cx: &gpui_kit::App) -> Option<String> {
        match self.local.read(cx).summary()?.head() {
            HeadState::Branch { name } => Some(format!("refs/heads/{name}")),
            _ => None,
        }
    }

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

    fn tags_open(&self, repository: &str) -> bool {
        self.sidebar
            .closed_folders
            .get(repository)
            .is_some_and(|kept| kept.contains(TAGS_OPEN_KEY))
    }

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
                    self.pending_head_reveal = false;
                    self.reveal_from_sidebar(head, cx);
                } else {
                    self.pending_head_reveal = true;
                }
            }
            RowAction::Uncommitted(id) => {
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
