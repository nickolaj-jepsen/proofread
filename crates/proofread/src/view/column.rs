//! The list column of a review: its tabs and the body of the one that is open.
//!
//! A tab is one entry: a [`ColumnTab`] (its name and its token in saved state),
//! the count the strip shows beside it, and one arm of [`Proofread::column_body`]
//! that draws its body. The strip shows [`ColumnTab::STRIP`], without
//! Threads where a review can have none; the "more" menu
//! lists [`Proofread::more_entries`], and choosing an entry opens that tab in the
//! same column with no tab selected in the strip. A view that joins the column
//! adds a variant, a name, an arm of the body and, when it lives under "more",
//! an entry; nothing else in the column changes.
//!
//! Which tab is open belongs to the review: it is saved with the review (the
//! workspace file for a restart, the review's own record for a switch), so
//! either brings the same tab back.

use gpui_kit::component::Icon;
use gpui_kit::component::input::InputState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};

use super::*;
use crate::branch;

/// The views of the list column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ColumnTab {
    /// The review's changed files: the map of the change.
    Files,
    /// The review's findings: the draft, in the order they are read.
    Findings,
    /// The forge's threads on the review.
    Threads,
    /// The review's description and commits: a tab of a local branch review,
    /// and under "more" for the rest.
    Commits,
    /// The analyzers the loaded plugins provide and the runs kept with the
    /// review, under "more".
    PluginRuns,
}

impl ColumnTab {
    /// The tabs of the strip, in order. Views under "more" are not here.
    pub(super) const STRIP: [Self; 3] = [Self::Files, Self::Findings, Self::Threads];

    /// What the tab is called, on the strip and in the "more" menu.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Findings => "Findings",
            Self::Threads => "Threads",
            Self::Commits => "Commits",
            Self::PluginRuns => "Plugin runs",
        }
    }

    /// The name saved state knows the tab by.
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Findings => "findings",
            Self::Threads => "threads",
            Self::Commits => "commits",
            Self::PluginRuns => "plugin-runs",
        }
    }

    /// The tab a saved token names. A token from another build opens the first
    /// tab.
    pub(super) fn from_token(token: Option<&str>) -> Self {
        [
            Self::Files,
            Self::Findings,
            Self::Threads,
            Self::Commits,
            Self::PluginRuns,
        ]
        .into_iter()
        .find(|tab| Some(tab.token()) == token)
        .unwrap_or(Self::Files)
    }
}

/// What the column shows of the review on screen.
pub(super) struct ColumnState {
    /// The open tab.
    pub(super) tab: ColumnTab,
    /// What the Findings tab keeps: the chosen finding and its list.
    pub(super) findings: super::findings_tab::FindingsTabState,
}

impl Default for ColumnState {
    fn default() -> Self {
        Self {
            tab: ColumnTab::Files,
            findings: Default::default(),
        }
    }
}

/// The name filter's text field, held by the window.
pub(super) struct NameFilter {
    pub(super) input: Entity<InputState>,
    pub(super) _subscription: Subscription,
}

impl NameFilter {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Proofread>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
        // The list narrows as the reviewer types: the view draws again with
        // every change of the text.
        let _subscription = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            input,
            _subscription,
        }
    }

    /// What the reviewer has typed.
    pub(super) fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }
}

/// One tab of the strip as it is drawn.
struct TabEntry {
    tab: ColumnTab,
    /// What follows the name; `None` while the count is not known yet.
    count: Option<usize>,
}

/// One item of the "more" menu.
pub(super) struct MoreEntry {
    pub(super) tab: ColumnTab,
}

impl Proofread {
    /// The column's tabs as the review on screen has them.
    fn tab_entries(&self, cx: &App) -> Vec<TabEntry> {
        let commits = self.commits_on_strip();
        let threads = self.threads_on_strip();
        ColumnTab::STRIP
            .into_iter()
            .filter(|tab| *tab != ColumnTab::Threads || threads)
            .chain(commits.then_some(ColumnTab::Commits))
            .map(|tab| TabEntry {
                tab,
                count: self.tab_count_of(tab, cx),
            })
            .collect()
    }

    /// The count a tab shows: what it lists.
    pub(super) fn tab_count_of(&self, tab: ColumnTab, cx: &App) -> Option<usize> {
        match tab {
            ColumnTab::Files => Some(self.detail.read(cx).file_entries().len()),
            ColumnTab::Findings => Some(
                self.review
                    .findings
                    .draft()
                    .map_or(0, |draft| draft.findings().len()),
            ),
            ColumnTab::Threads => match self.threads_state(cx) {
                Some(proofread_extensions::ForgeThreads::Loaded(set)) => Some(set.threads().len()),
                // Still reading, or unreadable: the body says which.
                Some(_) => None,
                // A review with no forge has no threads.
                None => Some(0),
            },
            ColumnTab::Commits => self
                .review
                .branch
                .as_ref()
                .and_then(|branch| branch.ready_comparison())
                .map(|ready| ready.commits().len()),
            ColumnTab::PluginRuns => None,
        }
    }

    /// Whether the review has a forge to keep threads: a local branch review has
    /// none, and is not given an empty place to look for them. The tab stays
    /// while it is open, as one saved by an earlier version may be.
    pub(super) fn threads_on_strip(&self) -> bool {
        self.is_forge_review() || self.review.column.tab == ColumnTab::Threads
    }

    /// Whether Commits is a tab of the strip: in a local branch review it is,
    /// and a pull request keeps it under "more".
    fn commits_on_strip(&self) -> bool {
        self.review.branch.is_some() && !self.reviewing_uncommitted()
    }

    /// The views the "more" menu opens in the column.
    pub(super) fn more_entries(&self) -> Vec<MoreEntry> {
        // What is not committed has no commits to list.
        let listed = self.commits_on_strip() || self.reviewing_uncommitted();
        let commits = (!listed).then_some(MoreEntry {
            tab: ColumnTab::Commits,
        });
        commits
            .into_iter()
            .chain([MoreEntry {
                tab: ColumnTab::PluginRuns,
            }])
            .collect()
    }

    /// Open one view in the column, and say so to the state file.
    pub(super) fn set_column_tab(&mut self, tab: ColumnTab, cx: &mut Context<Self>) {
        if tab == ColumnTab::Commits && matches!(self.active, Some(ActiveSource::Forge { .. })) {
            // The commits are read the first time they are wanted, and a
            // provider that does not list them is never asked.
            self.extensions
                .update(cx, |host, cx| host.show_forge_commits(cx));
        }
        if tab == ColumnTab::PluginRuns {
            // Its results are on screen.
            self.review.analyzers.mark_seen();
        }
        if self.review.column.tab != tab {
            self.review.column.tab = tab;
            // The tab is part of the review the state file keeps.
            self.note_review(cx);
        }
        cx.notify();
    }

    /// The tab strip and the "more" menu, drawn in the column's heading.
    pub(super) fn render_column_heading(&self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.tab_entries(cx);
        let open = self.review.column.tab;
        let selected = entries
            .iter()
            .position(|entry| entry.tab == open)
            .unwrap_or(usize::MAX);
        let tabs: Vec<ColumnTab> = entries.iter().map(|entry| entry.tab).collect();
        // The open tab is filled grey, as the boards draw it: the Kit's plain
        // tab takes its fill from the theme's active tab token. (The pill's fill
        // is the accent, which would make a tab louder than the screen's one
        // primary.)
        let strip = TabBar::new("proofread-list-tabs")
            .small()
            .selected_index(selected)
            .children(entries.iter().map(|entry| {
                let name = entry.tab.name();
                let count = entry.count;
                Tab::new()
                    .label(name)
                    .aria_label(match count {
                        Some(count) => format!("{name} · {count}"),
                        None => name.to_owned(),
                    })
                    .when_some(count, |tab, count| {
                        tab.suffix(
                            div()
                                .px(gpui_kit::rems(6. / 12.))
                                .rounded_full()
                                .bg(cx.theme().secondary)
                                .text_size(proofread_theme::SMALL)
                                .text_color(cx.theme().muted_foreground)
                                .child(count.to_string()),
                        )
                    })
            }))
            .on_click(cx.listener(move |this, index: &usize, window, cx| {
                if let Some(tab) = tabs.get(*index) {
                    this.show_list(*tab, window, cx);
                }
            }));
        let view = cx.entity();
        let runs_count = self.plugin_runs_count();
        let more = self.more_entries();
        let more_names = more
            .iter()
            .map(|entry| entry.tab.name())
            .collect::<Vec<_>>()
            .join(", ")
            .to_lowercase();
        let more_label = match self.plugin_runs_activity() {
            Some(activity) => format!("More: {more_names}. {activity}"),
            None => format!("More: {more_names}"),
        };
        let menu = Button::new("proofread-list-more")
            .small()
            .ghost()
            .icon(Icon::new(IconName::Ellipsis))
            .selected(more.iter().any(|entry| entry.tab == open))
            .accessibility_label(more_label.clone())
            .tooltip(more_label)
            .dropdown_menu(move |menu, _, _| {
                more.iter().fold(menu, |menu, entry| {
                    let tab = entry.tab;
                    let view = view.clone();
                    let name = match tab {
                        ColumnTab::PluginRuns if runs_count > 0 => {
                            format!("{} · {runs_count}", tab.name())
                        }
                        _ => tab.name().to_owned(),
                    };
                    menu.item(PopupMenuItem::new(name).checked(tab == open).on_click(
                        move |_, window, cx| {
                            view.update(cx, |this, cx| this.show_list(tab, window, cx));
                        },
                    ))
                })
            });
        div()
            .key_context(crate::COLUMN_CONTROLS_KEY_CONTEXT)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(strip))
            .child(
                div()
                    .relative()
                    .child(menu)
                    .children(self.plugin_runs_mark(cx)),
            )
            .into_any_element()
    }
}

impl Proofread {
    /// The body of the open view, and the footer every view shares.
    pub(super) fn column_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.review.column.tab {
            ColumnTab::Files => self.files_body(window, cx),
            tab => {
                let view = match tab {
                    ColumnTab::Findings => self.findings_tab(window, cx),
                    ColumnTab::Threads => self.threads_tab(cx),
                    ColumnTab::PluginRuns => self.plugin_runs_tab(cx),
                    _ => self.commits_tab(cx),
                };
                div()
                    .key_context(crate::COLUMN_CONTROLS_KEY_CONTEXT)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(view)
                    .into_any_element()
            }
        };
        div()
            .id("proofread-list-body")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(body)
            // What the last update did, in the column's footer.
            .children(self.render_revision_summary(cx))
            .into_any_element()
    }

    /// A line of words standing where a view has nothing to list.
    pub(super) fn column_note(id: &'static str, text: String, cx: &App) -> AnyElement {
        div()
            .id(id)
            .role(Role::Status)
            .test_support()
            .aria_label(text.clone())
            .px_3()
            .py_2()
            .text_size(proofread_theme::SMALL)
            .text_color(cx.theme().muted_foreground)
            .whitespace_normal()
            .child(text)
            .into_any_element()
    }

    /// The Commits view: the review's description, then its commits, with the
    /// states each has (reading, unreadable with a retry, cut off, not listed).
    fn commits_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div()
            .id("proofread-commits-tab")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar();
        match self.selected_entry(cx) {
            Some(SelectedEntry::Branch) => {
                body = match self
                    .review
                    .branch
                    .as_ref()
                    .and_then(|branch| branch.ready_comparison())
                {
                    Some(ready) => body.child(branch::commit_list(ready, cx)),
                    None => body.child(
                        super::loading::busy_line(
                            "proofread-commits-reading",
                            "Reading the feature's commits",
                            cx,
                        )
                        .px_3()
                        .py_2(),
                    ),
                };
            }
            Some(SelectedEntry::Forge { review, .. }) => {
                body = body.child(super::review_header::forge_review_details(&review, cx));
                let theme = cx.theme();
                if !review.description().is_empty() {
                    body = body.child(
                        div()
                            .id("proofread-review-description")
                            .role(Role::Label)
                            .test_support()
                            .aria_label(review.description().to_owned())
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(theme.border)
                            .text_size(proofread_theme::SMALL)
                            .whitespace_normal()
                            .child(review.description().to_owned()),
                    );
                }
                let commits = self.commits_view(cx);
                body = body.child(div().px_3().child(commits::render_commits(&commits, cx)));
            }
            _ => {
                body = body.child(Self::column_note(
                    "proofread-commits-none",
                    "This review has no description or commits to show.".to_owned(),
                    cx,
                ));
            }
        }
        body.into_any_element()
    }

    /// The footer of the Files view: the coverage total, with whose marks make
    /// it up, once anything is marked or needs another look. Nothing while
    /// coverage is Off or no file carries a mark: a review that does not use
    /// marks is never told how many it has not made.
    pub(super) fn render_coverage_footer(&self, cx: &App) -> Option<AnyElement> {
        let progress = self
            .detail
            .read(cx)
            .coverage_progress()
            .filter(|progress| progress.reviewed > 0 || progress.needs_look > 0)?;
        let text = progress.footer();
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-files-coverage")
                .role(Role::Status)
                .test_support()
                .aria_label(text.clone())
                .flex_shrink_0()
                .px_3()
                .py_1()
                .border_t_1()
                .border_color(theme.border)
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element(),
        )
    }
}
