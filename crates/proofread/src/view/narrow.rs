use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

use super::column::ColumnTab;
use super::*;
use proofread_ui_reader::detail::NarrowBar;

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

/// Adds to the lists' menu what a narrow row has no room for.
pub(super) type NarrowItems = Rc<dyn Fn(PopupMenu) -> PopupMenu>;

impl Proofread {
    pub(super) fn narrow_review(&self, window: &Window, cx: &App) -> bool {
        self.files_navigator(cx) && !self.list_column_fits(window)
    }

    /// The lists open over the diff from the row's tabs. While Finish review
    /// covers the diff there is nothing to open them over.
    pub(super) fn lists_open_over_the_diff(&self, window: &Window, cx: &App) -> bool {
        self.narrow_review(window, cx) && (!self.finish_is_open(cx) || self.finish_fits(window))
    }

    pub(super) fn narrow_items(&self, view_in_row: bool, cx: &mut Context<Self>) -> NarrowItems {
        let filter = (!self.file_filters_offered(cx).is_empty()
            || self.review.file_filter.active.is_some())
        .then(|| self.file_filter_label());
        let bar = NarrowBar {
            follow: self.narrow_follow(cx),
            editor_unavailable: self.editor_unavailable_in_short(cx),
            details: self.review_details(cx),
        };
        let rest = self
            .detail
            .update(cx, |detail, cx| detail.narrow_items(bar, view_in_row, cx));
        let view = cx.entity();
        Rc::new(move |menu| {
            let menu = match &filter {
                None => menu,
                Some(filter) => {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(filter.clone()).on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.open_file_filter_picker(window, cx));
                        }),
                    )
                }
            };
            rest(menu)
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
        self.review.narrow_list = true;
        self.history_focus.focus(window, cx);
        cx.notify();
    }

    /// A tab of the row: the one whose list is open over the diff closes it.
    pub(super) fn press_list_tab(
        &mut self,
        tab: ColumnTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review.narrow_list && self.review.column.tab == tab {
            self.close_narrow_list(window, cx);
        } else {
            self.show_list(tab, window, cx);
        }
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

    pub(super) fn render_narrow_list(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.review.narrow_list {
            return None;
        }
        let pane = self.render_history_pane(window, cx).into_any_element();
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-narrow-list")
                .role(Role::Group)
                .test_support()
                .aria_label("Review lists")
                .absolute()
                .inset_0()
                .flex()
                .on_key_down(
                    cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        let key = &event.keystroke;
                        if key.key == "escape" && !key.modifiers.modified() {
                            cx.stop_propagation();
                            this.close_narrow_list(window, cx);
                        }
                    }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .w(NARROW_LIST_WIDTH)
                        .max_w(gpui_kit::relative(0.9))
                        .h_full()
                        .bg(proofread_theme::look(cx).column)
                        .border_r_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .occlude()
                        .child(pane),
                )
                .child(
                    div()
                        .id("proofread-narrow-list-beside")
                        .flex_1()
                        .h_full()
                        .bg(theme.overlay)
                        .occlude()
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                // The press is for the list, not for the diff
                                // under it.
                                cx.stop_propagation();
                                window.prevent_default();
                                this.close_narrow_list(window, cx);
                            }),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn close_narrow_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.review.narrow_list {
            return;
        }
        self.review.narrow_list = false;
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn sync_narrow_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.review.narrow_list {
            return;
        }
        if !self.lists_open_over_the_diff(window, cx) {
            self.review.narrow_list = false;
        } else if self.detail_focus.contains_focused(window, cx) {
            // What was chosen in the list is being read.
            self.review.narrow_list = false;
        }
    }
}
