//! The frame a finding, a thread and the field they are written in share: a
//! heading band over words on the plain ground.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Div, Hsla, Rems, Styled, div, rems};

/// As wide as words are read comfortably.
const WIDTH: Rems = proofread_theme::at_base(600.);

/// The Kit pads what it draws under a line of the diff by this much.
const DIFF_PADDING: Rems = Rems(0.75);

/// Fills the room the diff leaves around a card, so that the card stands on the
/// ground of the lists and not on the code's.
pub fn ground_in_diff(cx: &App) -> Div {
    div()
        .mx(rems(-DIFF_PADDING.0))
        .my(rems(-DIFF_PADDING.0))
        .px(proofread_theme::INSET)
        .py(proofread_theme::INSET_WITHIN)
        .bg(proofread_theme::look(cx).column)
}

/// The room around a card in a list, so that its edge lines up with the words of
/// the rows above it.
pub fn in_list() -> Div {
    div().px(proofread_theme::INSET).py_1()
}

/// The card itself. A chosen card has a stronger edge.
pub fn frame<E: Styled>(card: E, is_chosen: bool, cx: &App) -> E {
    let theme = cx.theme();
    card.flex()
        .flex_col()
        .min_w_0()
        .max_w(WIDTH)
        .border_1()
        .border_color(if is_chosen { theme.input } else { theme.border })
        .rounded(theme.radius)
        .bg(theme.background)
        .text_size(proofread_theme::BODY)
        .text_color(theme.foreground)
}

/// The heading of a card. It rounds its own corners: a frame does not clip what
/// is in it. `is_alone` is a card folded to its heading.
pub fn band<E: Styled>(band: E, fill: Hsla, is_alone: bool, cx: &App) -> E {
    let theme = cx.theme();
    // Inside the frame's own edge.
    let radius = theme.radius - gpui_kit::px(1.); // house-lint: allow raw-px the frame's border is one pixel
    let band = band
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .min_h(proofread_theme::BAND)
        .pl(proofread_theme::INSET)
        .pr(proofread_theme::INSET_WITHIN)
        .bg(fill);
    if is_alone {
        band.rounded(radius)
    } else {
        band.rounded_t(radius)
            .border_b_1()
            .border_color(theme.border)
    }
}

/// What is under the heading, or under another part of the card.
pub fn part(is_first: bool, cx: &App) -> Div {
    let part = div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .px(proofread_theme::INSET)
        .py_2p5();
    if is_first {
        part
    } else {
        part.border_t_1().border_color(cx.theme().border)
    }
}
