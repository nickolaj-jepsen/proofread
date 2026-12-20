use gpui_kit::base::Placement;

use super::column::ColumnTab;
use super::*;
use proofread_ui_reader::detail::{NarrowAsk, NarrowBar};

impl Proofread {
    pub(super) fn list_column_fits(&self, window: &Window) -> bool {
        let rem = window.rem_size();
        let sidebar = if self.sidebar_shown() {
            self.effective_sidebar_width(window)
        } else {
            gpui_kit::Pixels::ZERO
        };
        window.viewport_size().width - sidebar
            >= HISTORY_MIN_WIDTH.to_pixels(rem) + crate::DIFF_USEFUL_WIDTH.to_pixels(rem)
                - gpui_kit::px(1.) // house-lint: allow raw-px a pixel of slack for fractional widths
    }

    pub(super) fn main_area_floor(files_navigator: bool) -> Rems {
        if files_navigator {
            crate::DIFF_USEFUL_WIDTH
        } else {
            DETAIL_MIN_WIDTH
        }
    }
}

const NARROW_LIST_WIDTH: Rems = proofread_theme::at_base(390.);

/// What the Kit's sheet spends on its title row, which the list under it must
/// leave: a little more than the row, so the sheet itself never scrolls.
const SHEET_TITLE_HEIGHT: Rems = rems(3.2);

impl Proofread {
    pub(super) fn narrow_review(&self, window: &Window, cx: &App) -> bool {
        self.files_navigator(cx) && !self.list_column_fits(window)
    }

    pub(super) fn narrow_bar(&self, window: &Window, cx: &App) -> Option<NarrowBar> {
        if !self.narrow_review(window, cx) {
            return None;
        }
        let name = ColumnTab::PluginRuns.name();
        Some(NarrowBar {
            findings: self.tab_count_of(ColumnTab::Findings, cx).unwrap_or(0),
            has_threads: self.threads_on_strip(),
            threads: self.tab_count_of(ColumnTab::Threads, cx),
            has_commits: !self.reviewing_uncommitted(),
            filter: (!self.file_filters_offered(cx).is_empty()
                || self.review.file_filter.active.is_some())
            .then(|| self.file_filter_label()),
            plugin_runs: match self.plugin_runs_activity() {
                Some(activity) => format!("{name} · {activity}"),
                None => name.to_owned(),
            },
            follow: self.narrow_follow(cx),
            editor_unavailable: self.editor_unavailable_in_short(cx),
            details: self.review_details(cx),
        })
    }

    fn narrow_follow(&self, cx: &App) -> (String, Option<String>) {
        match self.follow_control(cx) {
            Some(control) if control.following => ("Return to review".to_owned(), None),
            Some(_) => ("Follow this file".to_owned(), None),
            None => (
                "Follow this file".to_owned(),
                Some(
                    super::commands::follow_file(self, cx)
                        .unwrap_or_else(|| "Choose a file first.".to_owned()),
                ),
            ),
        }
    }

    fn review_details(&self, cx: &App) -> Vec<String> {
        match self.selected_entry(cx) {
            Some(SelectedEntry::Branch) => self
                .review
                .branch
                .as_ref()
                .map(branch::header_details)
                .unwrap_or_default(),
            Some(SelectedEntry::Forge { review, .. }) => forge_header_details(&review),
            _ => Vec::new(),
        }
    }

    pub(super) fn open_narrow_list(
        &mut self,
        tab: ColumnTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_column_tab(tab, cx);
        if self.review.narrow_list && window.has_active_sheet(cx) {
            self.history_focus.focus(window, cx);
            return;
        }
        self.review.narrow_list = true;
        let this = cx.entity();
        window.open_sheet_at(Placement::Left, cx, move |sheet, window, cx| {
            let width = NARROW_LIST_WIDTH
                .to_pixels(window.rem_size())
                .min(window.viewport_size().width);
            // The sheet's body scrolls and gives its content no height of its
            // own, so the list is given what is left under the title row: its
            // own lists scroll, and the sheet never does.
            let height = (window.viewport_size().height
                - cx.theme().sheet.margin_top
                - SHEET_TITLE_HEIGHT.to_pixels(window.rem_size()))
            .max(gpui_kit::Pixels::ZERO);
            let list = this.update(cx, |this, cx| this.render_narrow_list(window, cx));
            sheet
                .size(width)
                .resizable(false)
                .p_0()
                .title("Review lists")
                .child(div().w_full().h(height).child(list))
        });
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn show_list(
        &mut self,
        tab: ColumnTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.narrow_review(window, cx) {
            self.open_narrow_list(tab, window, cx);
        } else {
            self.set_column_tab(tab, cx);
            self.history_focus.focus(window, cx);
        }
    }

    fn render_narrow_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let pane = self.render_history_pane(window, cx).into_any_element();
        let list = div()
            .id("proofread-narrow-list")
            .test_support()
            .key_context(WORKSPACE_KEY_CONTEXT)
            .size_full()
            .flex()
            .flex_col();
        commands::bind_command_keys(list, cx)
            .on_action(
                cx.listener(|this, _: &crate::OpenCommandPalette, window, cx| {
                    this.open_command_palette(window, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .h(proofread_theme::BAND)
                    .px(proofread_theme::INSET)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(self.render_list_tabs(cx)),
            )
            .child(pane)
            .into_any_element()
    }

    pub(super) fn close_narrow_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.review.narrow_list {
            return;
        }
        self.review.narrow_list = false;
        if window.has_active_sheet(cx) {
            window.close_sheet(cx);
        }
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn sync_narrow_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.review.narrow_list {
            return;
        }
        if !window.has_active_sheet(cx) {
            self.review.narrow_list = false;
            self.detail_focus.focus(window, cx);
        } else if !self.narrow_review(window, cx) {
            let this = cx.entity();
            cx.defer_in(window, move |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.review.narrow_list = false;
                    window.close_sheet(cx);
                    this.history_focus.focus(window, cx);
                });
            });
        }
    }

    pub(super) fn on_narrow_ask(
        &mut self,
        ask: NarrowAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ask {
            NarrowAsk::Findings => self.show_list(ColumnTab::Findings, window, cx),
            NarrowAsk::Threads => self.show_list(ColumnTab::Threads, window, cx),
            NarrowAsk::Commits => self.show_list(ColumnTab::Commits, window, cx),
            NarrowAsk::PluginRuns => self.open_plugin_runs(window, cx),
            NarrowAsk::FileFilter => self.open_file_filter_picker(window, cx),
        }
    }
}
