//! The list column of a review: its tabs and the body of the one that is open.
//!
//! A tab is one entry: a [`ColumnTab`] (its name and its token in saved state),
//! the count the strip shows beside it, and one arm of [`Proofread::column_body`]
//! that draws its body. The strip shows [`ColumnTab::STRIP`]; the "more" menu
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
    /// The private draft's findings.
    Findings,
    /// The forge's threads on the review.
    Threads,
    /// The review's description and commits, under "more".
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
}

impl Default for ColumnState {
    fn default() -> Self {
        Self {
            tab: ColumnTab::Files,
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
        ColumnTab::STRIP
            .into_iter()
            .map(|tab| TabEntry {
                tab,
                count: self.tab_count(tab, cx),
            })
            .collect()
    }

    /// The count a tab shows: what it lists.
    fn tab_count(&self, tab: ColumnTab, cx: &App) -> Option<usize> {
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
            ColumnTab::Commits | ColumnTab::PluginRuns => None,
        }
    }

    /// The views the "more" menu opens in the column.
    pub(super) fn more_entries(&self) -> Vec<MoreEntry> {
        vec![
            MoreEntry {
                tab: ColumnTab::Commits,
            },
            MoreEntry {
                tab: ColumnTab::PluginRuns,
            },
        ]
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

    /// Open one view in the column and give it the keyboard.
    pub(super) fn select_column_tab(
        &mut self,
        tab: ColumnTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_column_tab(tab, cx);
        self.history_focus.focus(window, cx);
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
        let strip = TabBar::new("proofread-list-tabs")
            .underline()
            .xsmall()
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
                                .px_1()
                                .rounded_full()
                                .bg(cx.theme().muted)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(count.to_string()),
                        )
                    })
            }))
            .on_click(cx.listener(move |this, index: &usize, window, cx| {
                if let Some(tab) = tabs.get(*index) {
                    this.select_column_tab(*tab, window, cx);
                }
            }));
        let view = cx.entity();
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
            .xsmall()
            .ghost()
            .icon(Icon::new(IconName::Ellipsis))
            .selected(more.iter().any(|entry| entry.tab == open))
            .accessibility_label(more_label.clone())
            .tooltip(more_label)
            .dropdown_menu(move |menu, _, _| {
                more.iter().fold(menu, |menu, entry| {
                    let tab = entry.tab;
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(tab.name())
                            .checked(tab == open)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.select_column_tab(tab, window, cx));
                            }),
                    )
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
                    ColumnTab::Findings => self.findings_tab(cx),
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
    fn column_note(id: &'static str, text: String, cx: &App) -> AnyElement {
        div()
            .id(id)
            .role(Role::Status)
            .test_support()
            .aria_label(text.clone())
            .px_3()
            .py_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .whitespace_normal()
            .child(text)
            .into_any_element()
    }

    /// The Findings tab: today's list of the private draft's findings.
    fn findings_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.draft_rows(false, cx) {
            Some(rows) => div()
                .id("proofread-findings-tab")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(rows)
                .into_any_element(),
            None => Self::column_note(
                "proofread-findings-none",
                "Private findings are written in a branch review or a pull request.".to_owned(),
                cx,
            ),
        }
    }

    /// The Threads tab: today's list of the discussion.
    fn threads_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.discussion_panel_content(cx) {
            Some(list) => div()
                .id("proofread-threads-tab")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(list)
                .into_any_element(),
            None => Self::column_note(
                "proofread-threads-none",
                "A local branch review has no forge discussion, so it has no threads.".to_owned(),
                cx,
            ),
        }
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
                    None => body.child(Self::column_note(
                        "proofread-commits-reading",
                        "Reading the feature's commits…".to_owned(),
                        cx,
                    )),
                };
            }
            Some(SelectedEntry::Forge { review, .. }) => {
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
                            .text_xs()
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
    /// it up. Nothing while coverage is Off.
    pub(super) fn render_coverage_footer(&self, cx: &App) -> Option<AnyElement> {
        let text = self.detail.read(cx).coverage_progress()?.footer();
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
                .text_xs()
                .text_color(theme.foreground)
                .child(text)
                .into_any_element(),
        )
    }
}
