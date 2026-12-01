//! How a chosen option of a switch reads: a filled segment, never a faint tint.
//!
//! The Kit's selected style of an outline button is a shade lighter than its
//! neighbours, which is too little to see at a glance. The chosen option is
//! filled with the fill the theme names for a selected row, in a heavier weight,
//! so the choice is not by a tint alone. It stays an outline button, whose
//! border carries the keyboard's focus ring: a borderless filled button draws
//! only a faint line inside itself, and a dark primary fill leaves the ring too
//! little contrast.

use gpui_kit::base::Selectable as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::Styled as _;
use gpui_kit::base::StyledExt as _;

/// `button` drawn as the chosen option of its switch, or as one of the others.
pub(crate) fn chosen(button: Button, is_chosen: bool, theme: &Theme) -> Button {
    if is_chosen {
        button
            .outline()
            .selected(true)
            .bg(theme.list_active)
            .text_color(theme.foreground)
            .font_semibold()
    } else {
        button.outline().selected(false)
    }
}
