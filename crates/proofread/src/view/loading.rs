//! A line that says something is being read, with the Kit's indeterminate
//! indicator beside the words.
//!
//! The words stay: the indicator says that it is moving, the words say what is
//! being waited for, so neither is the only way to tell.

use gpui_kit::ElementId;
use gpui_kit::component::spinner::Spinner;

use super::*;

/// A status line named `id`: the indicator, then `words`. The caller adds the
/// padding that fits where the line stands.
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
