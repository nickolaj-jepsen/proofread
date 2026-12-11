//! A repository commit is read from its message into its patch. The message
//! has no viewport of its own; once it leaves the page, the virtualized diff
//! has the full pane and keeps its own file navigation and scroll position.

use gpui_kit::base::{InteractiveElementExt as _, ScrollableMask};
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

/// The portion of the reader's full-height slot still covered by the message.
/// Keep a layout floor even when a very long message fills the entire pane.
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
            // While the header is on screen a wheel over either surface moves
            // the page. At the diff the reader takes over; wheeling past its
            // start bubbles back to the page and reveals the message again.
            .when(in_header, |page| {
                page.child(ScrollableMask::new(Axis::Vertical, &scroll))
            })
            .child(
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
                            // The scroll extent is always one header. The diff
                            // itself only lays out rows in the visible space.
                            .pb(covered)
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .child(self.comparison),
                    ),
            )
            .when(in_header, |page| page.vertical_scrollbar(&scroll))
    }
}
