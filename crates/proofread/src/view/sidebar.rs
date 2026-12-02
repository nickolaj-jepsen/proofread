//! The repository sidebar: what the commit list shows, chosen from the
//! repository's own history, branches, remotes and worktrees.
//!
//! The sidebar's one purpose is choosing a scope. Choosing a row changes the
//! history the list column shows and marks the row as selected; nothing here
//! checks a branch out. The sections that list reviews and start them (waiting
//! for your review, reviews in progress, the two starting buttons) sit above
//! the Repository section and are built by later changes; this region keeps the
//! room for them.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use proofread_git::{HeadState, RefKind, RefTip};

use super::Proofread;
use crate::local_git::{self, LocalRepositoryState};
use crate::{SIDEBAR_KEY_CONTEXT, ToggleSidebar, WORKSPACE_KEY_CONTEXT};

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
    /// The width the reviewer last chose, in rems, exactly as saved: a window
    /// too small for it leaves it alone, so a larger one brings it back.
    pub(super) saved_width_rem: Option<f32>,
    /// The width this window starts from, in rems.
    pub(super) width_rem: f32,
    /// Keyboard ownership of the sidebar.
    pub(super) focus: FocusHandle,
    /// The row the keyboard cursor is on, by id.
    cursor: Option<String>,
    /// The remotes the reviewer opened to list their branches.
    opened_remotes: BTreeSet<String>,
}

impl SidebarState {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            collapsed: false,
            review_open: false,
            saved_width_rem: None,
            width_rem: crate::SIDEBAR_INITIAL_WIDTH.0,
            focus,
            cursor: None,
            opened_remotes: BTreeSet::new(),
        }
    }
}

/// What choosing a row does.
#[derive(Clone)]
pub(super) enum RowAction {
    /// The repository's own history: no ref is inspected.
    AllCommits,
    /// One branch's history, local or cached remote.
    Branch(RefTip),
    /// One of the repository's existing checkouts.
    Worktree { path: PathBuf, name: String },
    /// Open or close a remote's list of branches.
    Remote(String),
    /// Replace the window's review with this one, by its identity.
    Review(String),
    /// Open the pull request at this address, as a typed address would.
    WaitingPullRequest(String),
}

/// What a sentence in the sidebar offers to do.
#[derive(Clone)]
pub(super) enum NoticeAction {
    /// Ask for the provider's account.
    ConnectAccount(String),
    /// Read the waiting list again.
    RefreshWaiting,
}

#[derive(Clone)]
pub(super) struct Row {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) detail: Option<String>,
    pub(super) selected: bool,
    pub(super) indent: bool,
    pub(super) expanded: Option<bool>,
    pub(super) action: RowAction,
    /// A second line, for a row that says more than a name.
    pub(super) second_line: Option<String>,
    /// Whether the row offers to try again, as a review that could not be
    /// reopened does.
    pub(super) retry: bool,
}

pub(super) enum Entry {
    /// "Waiting for your review": its heading and refresh control.
    Waiting,
    /// A sentence with, when it has one, the button that acts on it.
    Notice {
        id: &'static str,
        text: String,
        action: Option<(&'static str, String, NoticeAction)>,
    },
    /// The two buttons that start a review, above the repository.
    Starters,
    Heading(&'static str),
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
        !self.sidebar.collapsed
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
        let hidden = self.sidebar.collapsed;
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
            .small()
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
        self.sidebar.collapsed = !self.sidebar.collapsed;
        // The keyboard must not stay in a region that is no longer drawn.
        if self.sidebar.collapsed && self.sidebar.focus.contains_focused(window, cx) {
            self.history_focus.focus(window, cx);
        }
        self.persist_workspace(cx);
        cx.notify();
    }

    /// The reviews in progress, as the sidebar lists them: each with how far the
    /// reviewer got and when, or why it could not be reopened.
    fn sidebar_review_entries(&self, cx: &gpui_kit::App) -> Vec<Entry> {
        let reviews = self.review_entries(cx);
        if reviews.is_empty() {
            return Vec::new();
        }
        let now = crate::clock::Clock::now(cx);
        let mut entries = vec![Entry::Heading("Reviews in progress")];
        entries.extend(reviews.into_iter().map(|review| {
            Entry::Row(Row {
                id: format!("proofread-sidebar-review/{}", review.id),
                label: review.known.name(),
                detail: None,
                selected: review.on_screen,
                indent: false,
                expanded: None,
                second_line: Some(review.detail(now)),
                retry: review.failure.is_some() && review.known.unopenable.is_none(),
                action: RowAction::Review(review.id),
            })
        }));
        entries
    }

    fn sidebar_entries(&self, cx: &gpui_kit::App) -> Vec<Entry> {
        let local = self.local.read(cx);
        let Some(summary) = local.summary() else {
            let note = match local.state() {
                LocalRepositoryState::Opening { .. } => Err("Opening the repository".to_owned()),
                _ => Ok("Open a repository to see its history, branches and worktrees.".to_owned()),
            };
            let mut entries = self.sidebar_review_entries(cx);
            entries.extend([
                Entry::Starters,
                Entry::Heading("Repository"),
                match note {
                    Ok(note) => Entry::Note("proofread-sidebar-note", note),
                    Err(busy) => Entry::Busy("proofread-sidebar-note", busy),
                },
            ]);
            return entries;
        };
        let inspected: Option<String> = self
            .inspected_ref()
            .map(|tip| tip.name().to_owned())
            .or_else(|| local.target().map(str::to_owned));
        let checked_out = match summary.head() {
            HeadState::Branch { name } => Some(format!("refs/heads/{name}")),
            _ => None,
        };
        let mut entries = self.sidebar_waiting_entries(cx);
        entries.extend(self.sidebar_review_entries(cx));
        entries.extend([
            Entry::Starters,
            Entry::Heading("Repository"),
            Entry::Row(Row {
                id: "proofread-sidebar-all-commits".to_owned(),
                label: "All commits".to_owned(),
                detail: None,
                selected: inspected.is_none(),
                indent: false,
                expanded: None,
                second_line: None,
                retry: false,
                action: RowAction::AllCommits,
            }),
        ]);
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
            entries.push(Entry::Heading("Branches"));
        }
        for tip in branches {
            entries.push(Entry::Row(Row {
                id: format!("proofread-sidebar-ref/{}", tip.name()),
                label: tip.display(),
                detail: (Some(tip.name()) == checked_out.as_deref())
                    .then(|| "checked out".to_owned()),
                selected: inspected.as_deref() == Some(tip.name()),
                indent: false,
                expanded: None,
                second_line: None,
                retry: false,
                action: RowAction::Branch(tip.clone()),
            }));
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
            entries.push(Entry::Heading("Remotes"));
        }
        for (remote, tips) in remotes {
            // The remote holding the chosen branch is open, so the selected row
            // is never hidden.
            let holds_choice = tips
                .iter()
                .any(|tip| inspected.as_deref() == Some(tip.name()));
            let open = holds_choice || self.sidebar.opened_remotes.contains(&remote);
            entries.push(Entry::Row(Row {
                id: format!("proofread-sidebar-remote/{remote}"),
                label: remote.clone(),
                detail: Some(match tips.len() {
                    1 => "1 branch".to_owned(),
                    count => format!("{count} branches"),
                }),
                selected: false,
                indent: false,
                expanded: Some(open),
                second_line: None,
                retry: false,
                action: RowAction::Remote(remote.clone()),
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
                        expanded: None,
                        second_line: None,
                        retry: false,
                        action: RowAction::Branch(tip.clone()),
                    }));
                }
            }
        }

        if !catalog.worktrees().is_empty() {
            entries.push(Entry::Heading("Worktrees"));
        }
        for entry in catalog.worktrees() {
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
                expanded: None,
                second_line: None,
                retry: false,
                action: RowAction::Worktree {
                    path: entry.path().to_path_buf(),
                    name: entry.name().to_owned(),
                },
            }));
        }
        entries
    }

    /// The sidebar region, to be given its width by the layout.
    pub(super) fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let entries = self.sidebar_entries(cx);
        let has_keyboard = self.sidebar.focus.contains_focused(window, cx);
        // The region's outline follows the keyboard in use, as the panes' do.
        let outlined = has_keyboard && window.last_input_was_keyboard();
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
                Entry::Starters => list.child(self.render_sidebar_starters(cx)),
                Entry::Waiting => list.child(self.render_waiting_heading(cx)),
                Entry::Notice { id, text, action } => {
                    list.child(self.render_sidebar_notice(id, text, action, cx))
                }
                Entry::Heading(title) => {
                    let is_repository = title == "Repository";
                    list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .pt_3()
                            .pb_1()
                            .text_size(crate::theme::SMALL)
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(div().child(title))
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
                                            .child(head),
                                    )
                                })
                            }),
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
                        .text_size(crate::theme::SMALL)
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
            .border_2()
            .border_color(crate::theme::focus_outline(outlined, &theme))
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
            .child(list)
            .into_any_element()
    }

    /// "Review pull request…" and "Compare branches…": the two ways to start a
    /// review, which open the same pickers as the palette's commands.
    ///
    /// The region is one tab stop with its own keyboard model, so the buttons
    /// are not stops of their own; their keys are on their tooltips and in the
    /// palette.
    fn render_sidebar_starters(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("proofread-sidebar-starters")
            .flex()
            .flex_wrap()
            .gap_2()
            .px_3()
            .pt_2()
            .pb_1()
            .child(
                Button::new("proofread-sidebar-review-pull-request")
                    .small()
                    .outline()
                    .tab_stop(false)
                    .label("Review pull request…")
                    .tooltip_with_action(
                        "Review a pull request from its link, without a local clone",
                        &crate::OpenPullRequest,
                        Some(WORKSPACE_KEY_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.run_command("review-pull-request", window, cx);
                    })),
            )
            .child(
                Button::new("proofread-sidebar-compare-branches")
                    .small()
                    .outline()
                    .tab_stop(false)
                    .label("Compare branches…")
                    .tooltip_with_action(
                        "Review the change between two branches",
                        &crate::CompareBranches,
                        Some(WORKSPACE_KEY_CONTEXT),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.run_command("compare-branches", window, cx);
                    })),
            )
            .into_any_element()
    }

    /// A sentence of the sidebar with the button that acts on it.
    fn render_sidebar_notice(
        &self,
        id: &'static str,
        text: String,
        action: Option<(&'static str, String, NoticeAction)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .px_3()
            .py_1()
            .child(
                div()
                    .id(id)
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .text_size(crate::theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(text),
            )
            .when_some(action, |this, (button, label, action)| {
                this.child(
                    Button::new(button)
                        .xsmall()
                        .outline()
                        .tab_stop(false)
                        .label(label)
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| match &action {
                                NoticeAction::ConnectAccount(provider) => {
                                    this.connect_account_for_waiting(provider.clone(), window, cx)
                                }
                                NoticeAction::RefreshWaiting => {
                                    this.run_command("refresh-waiting", window, cx)
                                }
                            },
                        )),
                )
            })
            .into_any_element()
    }

    fn render_sidebar_row(&self, row: Row, is_cursor: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let selected = row.selected;
        let label = match (&row.detail, &row.second_line) {
            (Some(detail), _) => format!("{} · {detail}", row.label),
            (None, Some(second)) => format!("{} · {second}", row.label),
            (None, None) => row.label.clone(),
        };
        let two_lines = row.second_line.is_some();
        let retry_id = match (&row.action, row.retry) {
            (RowAction::Review(id), true) => Some(id.clone()),
            _ => None,
        };
        let action = row.action.clone();
        let id = row.id.clone();
        div()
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
            .border_color(crate::theme::focus_outline(is_cursor, theme))
            .when(row.indent, |this| this.pl_6())
            .text_color(theme.foreground)
            .when(selected, |this| this.bg(theme.list_active))
            .when(!selected, |this| {
                this.hover(|style| style.bg(theme.list_hover))
            })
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
                            .when(selected, |this| this.font_medium())
                            .child(row.label),
                    )
                    .when_some(row.second_line, |this, second| {
                        this.child(
                            div()
                                .min_w_0()
                                .text_size(crate::theme::SMALL)
                                .text_color(if retry_id.is_some() {
                                    theme.danger
                                } else {
                                    theme.muted_foreground
                                })
                                .child(second),
                        )
                    }),
            )
            .when_some(retry_id.clone(), |this, id| {
                this.child(
                    Button::new(format!("proofread-sidebar-review-retry/{id}"))
                        .xsmall()
                        .outline()
                        .flex_shrink_0()
                        .tab_stop(false)
                        .label("Try again")
                        .tooltip("Open this review again, at the revisions it was pinned to")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.switch_review(&id, window, cx);
                        })),
                )
            })
            .when_some(row.detail, |this, detail| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .max_w_24()
                        .truncate()
                        .text_size(crate::theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.sidebar.cursor = Some(id.clone());
                this.apply_sidebar_action(&action, window, cx);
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
                    .find(|row| row.selected)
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
            let action = row.action.clone();
            self.apply_sidebar_action(&action, window, cx);
        }
    }

    /// Right opens the remote under the cursor and left closes it (or, on one of
    /// its branches, closes the remote that holds it).
    fn open_sidebar_remote(&mut self, open: bool, cx: &mut Context<Self>) {
        let rows = self.sidebar_rows(cx);
        let entries = self.sidebar_entries(cx);
        let Some(id) = self.sidebar_cursor_id(&entries, cx) else {
            return;
        };
        let Some(position) = rows.iter().position(|row| row.id == id) else {
            return;
        };
        let remote = match &rows[position].action {
            RowAction::Remote(remote) => Some(remote.clone()),
            RowAction::Branch(tip) if rows[position].indent && !open => tip
                .name()
                .strip_prefix("refs/remotes/")
                .and_then(|rest| rest.split_once('/'))
                .map(|(remote, _)| remote.to_owned()),
            _ => None,
        };
        let Some(remote) = remote else {
            return;
        };
        if open {
            self.sidebar.opened_remotes.insert(remote);
        } else {
            self.sidebar.opened_remotes.remove(&remote);
            self.sidebar.cursor = Some(format!("proofread-sidebar-remote/{remote}"));
        }
        cx.notify();
    }

    fn apply_sidebar_action(
        &mut self,
        action: &RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            RowAction::AllCommits => self.choose_ref(None, cx),
            RowAction::Branch(tip) => self.choose_ref(Some(tip.clone()), cx),
            RowAction::Worktree { path, name } => {
                self.choose_worktree(path.clone(), name.clone(), cx)
            }
            RowAction::Remote(remote) => {
                if !self.sidebar.opened_remotes.remove(remote) {
                    self.sidebar.opened_remotes.insert(remote.clone());
                }
            }
            RowAction::Review(id) => self.switch_review(id, window, cx),
            RowAction::WaitingPullRequest(address) => {
                self.open_waiting_pull_request(address.clone(), window, cx)
            }
        }
        cx.notify();
    }
}
