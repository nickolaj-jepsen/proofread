use gpui_kit::ElementId;
use gpui_kit::component::spinner::Spinner;

use super::*;

pub(super) fn busy_line(
    id: impl Into<ElementId>,
    words: impl Into<String>,
    cx: &App,
) -> impl IntoElement + gpui_kit::Styled {
    let words = words.into();
    div()
        .id(id)
        .role(Role::Status)
        .test_support()
        .aria_label(words.clone())
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_size(proofread_theme::SMALL)
        .text_color(cx.theme().muted_foreground)
        .whitespace_normal()
        .child(Spinner::new().xsmall())
        .child(words)
}
