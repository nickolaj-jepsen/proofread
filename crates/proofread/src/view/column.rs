use gpui_kit::component::Icon;
use gpui_kit::component::input::InputState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};

use super::narrow::NarrowItems;
use super::*;
use crate::branch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ColumnTab {
    Files,
    Findings,
    Threads,
    Commits,
    PluginRuns,
    /// Only while the uses of a name are asked for, and never saved.
    Uses,
}

impl ColumnTab {
    pub(super) const STRIP: [Self; 3] = [Self::Files, Self::Findings, Self::Threads];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Findings => "Findings",
            Self::Threads => "Threads",
            Self::Commits => "Commits",
            Self::PluginRuns => "Plugin runs",
            Self::Uses => "Uses",
        }
    }

    pub(super) fn token(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Findings => "findings",
            Self::Threads => "threads",
            Self::Commits => "commits",
            Self::PluginRuns => "plugin-runs",
            Self::Uses => "uses",
        }
    }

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

pub(super) struct ColumnState {
    pub(super) tab: ColumnTab,
    pub(super) findings: super::findings_tab::FindingsTabState,
    pub(super) commits_scroll: VirtualListScrollHandle,
    /// Where a run of commits chosen with Shift starts.
    pub(super) commit_anchor: Option<String>,
    /// Why the commits asked for are not shown.
    pub(super) commits_note: Option<String>,
}

impl Default for ColumnState {
    fn default() -> Self {
        Self {
            tab: ColumnTab::Files,
            findings: Default::default(),
            commits_scroll: VirtualListScrollHandle::new(),
            commit_anchor: None,
            commits_note: None,
        }
    }
}

pub(super) struct NameFilter {
    pub(super) input: Entity<InputState>,
    pub(super) _subscription: Subscription,
}

impl NameFilter {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Proofread>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
        let _subscription = cx.observe(&input, |_, _, cx| cx.notify());
        Self {
            input,
            _subscription,
        }
    }

    pub(super) fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }
}

struct TabEntry {
    tab: ColumnTab,
    count: Option<usize>,
}

pub(super) struct MoreEntry {
    pub(super) tab: ColumnTab,
}

impl Proofread {
    fn tab_entries(&self, cx: &App) -> Vec<TabEntry> {
        let commits = self.commits_on_strip();
        let threads = self.threads_on_strip();
        ColumnTab::STRIP
            .into_iter()
            .filter(|tab| *tab != ColumnTab::Threads || threads)
            .chain(commits.then_some(ColumnTab::Commits))
            .chain(self.code.uses.is_some().then_some(ColumnTab::Uses))
            .map(|tab| TabEntry {
                tab,
                count: self.tab_count_of(tab, cx),
            })
            .collect()
    }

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
                Some(proofread_extensions::ForgeThreads::Loaded(set)) => {
                    Some(proofread_review_discussion::ThreadCount::of(set.threads()).left())
                }
                Some(_) => None,
                None => Some(0),
            },
            ColumnTab::Commits => self
                .review
                .branch
                .as_ref()
                .and_then(|branch| branch.own_comparison())
                .map(|own| own.commits().len()),
            ColumnTab::PluginRuns => None,
            ColumnTab::Uses => self.uses_count(),
        }
    }

    /// The tab stays while it is open, as one saved by an earlier version may
    /// be.
    pub(super) fn threads_on_strip(&self) -> bool {
        self.is_forge_review() || self.review.column.tab == ColumnTab::Threads
    }

    fn commits_on_strip(&self) -> bool {
        self.review.branch.is_some() && !self.reviewing_uncommitted()
    }

    pub(super) fn more_entries(&self) -> Vec<MoreEntry> {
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

    pub(super) fn set_column_tab(&mut self, tab: ColumnTab, cx: &mut Context<Self>) {
        if tab == ColumnTab::Commits && matches!(self.active, Some(ActiveSource::Forge { .. })) {
            self.extensions
                .update(cx, |host, cx| host.show_forge_commits(cx));
        }
        if tab == ColumnTab::PluginRuns {
            self.review.analyzers.mark_seen();
        }
        if self.review.column.tab != tab {
            self.review.column.tab = tab;
            self.note_review(cx);
        }
        cx.notify();
    }

    /// The tabs of the list column, which stand over it in the window's row.
    /// About what the tabs and their menu take in a narrow row, in pixels at the
    /// base font.
    pub(super) fn tabs_width(&self, cx: &App) -> f32 {
        let tab = |entry: &TabEntry| {
            let count = entry.count.filter(|count| *count > 0);
            let count = count.map_or(0., |count| count.to_string().len() as f32 * 7.5 + 18.);
            entry.tab.name().len() as f32 * 7. + count + 12.
        };
        self.tab_entries(cx).iter().map(tab).sum::<f32>() + 36.
    }

    /// With `narrow`, the lists open over the diff, and their menu also holds
    /// what that adds.
    pub(super) fn render_list_tabs(
        &self,
        narrow: Option<NarrowItems>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.files_navigator(cx) {
            return self.render_history_tabs(cx);
        }
        let entries = self.tab_entries(cx);
        let open = (narrow.is_none() || self.review.narrow_list).then_some(self.review.column.tab);
        let fills = narrow.is_none();
        let strip = tab_strip(
            entries
                .iter()
                .map(|entry| (entry.tab.name(), entry.count))
                .collect(),
            entries.iter().position(|entry| Some(entry.tab) == open),
            cx.listener(move |this, index: &usize, window, cx| {
                if let Some(entry) = entries.get(*index) {
                    this.press_list_tab(entry.tab, window, cx);
                }
            }),
            cx,
        );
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
            .selected(more.iter().any(|entry| Some(entry.tab) == open))
            .accessibility_label(more_label.clone())
            .tooltip(more_label)
            .dropdown_menu(move |menu, _, _| {
                let menu = more.iter().fold(menu, |menu, entry| {
                    let tab = entry.tab;
                    let view = view.clone();
                    let name = match tab {
                        ColumnTab::PluginRuns if runs_count > 0 => {
                            format!("{} · {runs_count}", tab.name())
                        }
                        _ => tab.name().to_owned(),
                    };
                    menu.item(
                        PopupMenuItem::new(name)
                            .checked(Some(tab) == open)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.show_list(tab, window, cx));
                            }),
                    )
                });
                match &narrow {
                    Some(items) => items(menu),
                    None => menu,
                }
            });
        let more = div()
            .relative()
            // On the tabs' line, which is below the row's middle.
            .self_end()
            .mb_1()
            .child(menu)
            .children(self.plugin_runs_mark(cx))
            .into_any_element();
        tabs_over_the_list(strip, Some(more), fills)
    }

    fn render_history_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let detail = self.detail.read(cx);
        let files = detail.has_comparison().then(|| detail.file_entries().len());
        let history = if self.follow.is_some() {
            follow::PANE_TITLE
        } else {
            HISTORY_PANE_TITLE
        };
        let mut tabs = vec![(history, None), (ColumnTab::Files.name(), files)];
        if self.code.uses.is_some() {
            tabs.push((ColumnTab::Uses.name(), self.uses_count()));
        }
        let open = if self.lists_uses(cx) {
            2
        } else {
            usize::from(self.lists_commit_files(cx))
        };
        let strip = tab_strip(
            tabs,
            Some(open),
            cx.listener(|this, index: &usize, window, cx| {
                if *index < 2 {
                    this.commit_files_open = *index == 1;
                }
                this.show_history_uses(*index == 2, cx);
                this.history_focus.focus(window, cx);
                cx.notify();
            }),
            cx,
        );
        tabs_over_the_list(strip, None, true)
    }

    /// Brings the commits to the front of the column that lists them.
    pub(super) fn show_history(&mut self, cx: &mut Context<Self>) {
        self.commit_files_open = false;
        self.show_history_uses(false, cx);
        cx.notify();
    }

    /// Whether the column lists the files of the commit that is shown, in place
    /// of the commits.
    pub(super) fn lists_commit_files(&self, cx: &App) -> bool {
        self.commit_files_open
            && self.active.is_some()
            && !self.files_navigator(cx)
            && !self.lists_uses(cx)
    }

    pub(super) fn commit_files_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let detail = self.detail.read(cx);
        if detail.has_comparison() || detail.is_pending() || detail.has_failed() {
            return self.files_body(window, cx);
        }
        Self::column_note(
            "proofread-commit-files-none",
            "Choose a commit to list the files it changes.".to_owned(),
            cx,
        )
    }
}

fn tab_strip(
    tabs: Vec<(&'static str, Option<usize>)>,
    selected: Option<usize>,
    on_click: impl Fn(&usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> TabBar {
    TabBar::new("proofread-list-tabs")
        .underline()
        .small()
        .selected_index(selected.unwrap_or(usize::MAX))
        .children(tabs.into_iter().map(|(name, count)| {
            Tab::new()
                .label(name)
                .aria_label(match count {
                    Some(count) => format!("{name} · {count}"),
                    None => name.to_owned(),
                })
                .when_some(count.filter(|count| *count > 0), |tab, count| {
                    tab.suffix(
                        div()
                            .id(format!("proofread-tab-count/{name}"))
                            .role(Role::Label)
                            .test_support()
                            .aria_label(count.to_string())
                            .px(proofread_theme::at_base(6.))
                            .rounded_full()
                            .bg(cx.theme().secondary)
                            .text_size(proofread_theme::SMALL)
                            .text_color(cx.theme().muted_foreground)
                            .child(count.to_string()),
                    )
                })
        }))
        .on_click(on_click)
}

/// The tabs fill the width of their column, or take only their own in a row
/// that has no column under it.
fn tabs_over_the_list(strip: TabBar, more: Option<AnyElement>, fills: bool) -> AnyElement {
    div()
        .key_context(crate::COLUMN_CONTROLS_KEY_CONTEXT)
        .flex()
        .when(fills, |tabs| tabs.flex_1())
        .h_full()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(
            div()
                .when(fills, |strip| strip.flex_1())
                .min_w_0()
                .self_end()
                // The chosen tab's line lies on the row's own hairline.
                .mb(px(-1.)) // house-lint: allow raw-px the width of the hairline it covers
                .child(strip),
        )
        .children(more)
        .into_any_element()
}

impl Proofread {
    pub(super) fn column_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.review.column.tab {
            ColumnTab::Files => self.files_body(window, cx),
            tab => {
                let view = match tab {
                    ColumnTab::Uses => self.uses_tab(window, cx),
                    ColumnTab::Findings => self.findings_tab(window, cx),
                    ColumnTab::Threads => self.threads_tab(cx),
                    ColumnTab::PluginRuns => self.plugin_runs_tab(cx),
                    _ => self.commits_tab(window, cx),
                };
                Self::with_controls(view)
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
            .children(self.render_revision_summary(cx))
            .into_any_element()
    }

    /// Enter presses the buttons in it, and is not the list's.
    pub(super) fn with_controls(view: AnyElement) -> AnyElement {
        div()
            .key_context(crate::COLUMN_CONTROLS_KEY_CONTEXT)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(view)
            .into_any_element()
    }

    pub(super) fn column_note(id: &'static str, text: String, cx: &App) -> AnyElement {
        div()
            .id(id)
            .role(Role::Status)
            .test_support()
            .aria_label(text.clone())
            .px(proofread_theme::INSET)
            .py_2()
            .text_size(proofread_theme::SMALL)
            .text_color(cx.theme().muted_foreground)
            .whitespace_normal()
            .child(text)
            .into_any_element()
    }

    fn commits_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let entry = self.selected_entry(cx);
        if let Some(branch) = self
            .review
            .branch
            .as_ref()
            .filter(|_| matches!(entry, Some(SelectedEntry::Branch)))
        {
            let unsupported = self.revision_check_unsupported_by(cx);
            let list = self.review_commit_list(window, cx).unwrap_or_else(|| {
                super::loading::busy_line(
                    "proofread-commits-reading",
                    "Reading the feature's commits",
                    cx,
                )
                .px(proofread_theme::INSET)
                .py_2()
                .into_any_element()
            });
            return div()
                .id("proofread-commits-tab")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(div().flex_shrink_0().child(branch::comparison_facts(
                    branch,
                    unsupported,
                    cx,
                )))
                .child(list)
                .into_any_element();
        }
        let mut body = div()
            .id("proofread-commits-tab")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar();
        match entry {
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
                            .px(proofread_theme::INSET)
                            .py_2()
                            .border_b_1()
                            .border_color(theme.border)
                            .text_size(proofread_theme::SMALL)
                            .child(selectable("description", review.description().to_owned())),
                    );
                }
                let commits = self.commits_view(cx);
                body = body.child(
                    div()
                        .px(proofread_theme::INSET)
                        .child(commits::render_commits(&commits, cx)),
                );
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

    pub(super) fn render_coverage_footer(&self, cx: &App) -> Option<AnyElement> {
        let progress = self
            .detail
            .read(cx)
            .coverage_progress()
            .filter(|progress| progress.files > 0)?;
        let text = progress.footer();
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-files-coverage")
                .role(Role::Status)
                .test_support()
                .aria_label(text.clone())
                .flex_shrink_0()
                .px(proofread_theme::INSET)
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
