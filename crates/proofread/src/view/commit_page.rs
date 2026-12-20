use gpui_kit::base::{InteractiveElementExt as _, ScrollBounce, ScrollableMask};
use gpui_kit::{AnyElement, App, Axis, IntoElement, RenderOnce, ScrollHandle, Window, div};

use super::*;

#[derive(IntoElement)]
pub(super) struct CommitPage {
    pub(super) id: String,
    pub(super) header: AnyElement,
    pub(super) comparison: AnyElement,
    pub(super) detail: Entity<ReviewDetail>,
}

struct PageState {
    scroll: ScrollHandle,
    _navigation: Subscription,
}

fn unread(scroll: &ScrollHandle, floor: Pixels) -> Pixels {
    (scroll.max_offset().y + scroll.offset().y).clamp(
        Pixels::ZERO,
        (scroll.bounds().size.height - floor).max(Pixels::ZERO),
    )
}

impl RenderOnce for CommitPage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window
            .use_keyed_state(format!("commit-page/{}", self.id), cx, |_, cx| {
                let mut last = self.detail.read(cx).position();
                let navigation =
                    cx.observe(&self.detail, move |page: &mut PageState, detail, cx| {
                        let position = detail.read(cx).position();
                        if last.is_some() && position.is_some() && last != position {
                            // A file picker or change key lands in the patch even
                            // if the message currently occupies the entire pane.
                            page.scroll.scroll_to_bottom();
                            cx.notify();
                        }
                        last = position;
                    });
                PageState {
                    scroll: ScrollHandle::new(),
                    _navigation: navigation,
                }
            })
            .read(cx)
            .scroll
            .clone();
        let floor = DETAIL_COMPARISON_MIN_HEIGHT.to_pixels(window.rem_size());
        let covered = unread(&scroll, floor);
        let measured = scroll.clone();
        let in_header =
            scroll.offset().y == Pixels::ZERO || -scroll.offset().y < scroll.max_offset().y;
        div()
            .on_children_prepainted(move |_, window, _| {
                if unread(&measured, floor) != covered {
                    window.request_animation_frame();
                }
            })
            .id("proofread-commit-page")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(in_header, |page| {
                page.child(ScrollableMask::new(Axis::Vertical, &scroll))
            })
            .child(
                // The diff inside is a scroll area of the Kit, which on macOS
                // stretches at its top instead of letting the wheel through,
                // unless the area around it is one the Kit knows of as well.
                // This one never stretches: the header is not the page's end.
                ScrollBounce::new(
                    "proofread-commit-page-area",
                    &scroll,
                    div()
                        .id("proofread-commit-page-scroll")
                        .size_full()
                        .flex()
                        .flex_col()
                        .track_scroll(&scroll)
                        .overflow_y_scroll()
                        .lock_scroll_axis()
                        .child(self.header)
                        .child(
                            div()
                                .h_full()
                                .pb(covered)
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .child(self.comparison),
                        ),
                )
                .enabled(false),
            )
            .when(in_header, |page| page.vertical_scrollbar(&scroll))
    }
}
