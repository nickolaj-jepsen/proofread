//! How a chosen option of a switch reads: filled with the text colour, its words
//! in the background colour, as the boards draw a segmented switch.
//!
//! The Kit's selected style of an outline button is a shade lighter than its
//! neighbours, which is too little to see at a glance. The chosen option stays
//! an outline button, so the Kit draws the keyboard's ring around it as around
//! its neighbours, and its words are heavier, so the choice is not by colour
//! alone.

use gpui_kit::Styled as _;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::Button;

/// `button` drawn as the chosen option of its switch, or as one of the others.
pub(crate) fn chosen(button: Button, is_chosen: bool, theme: &Theme) -> Button {
    if is_chosen {
        button
            .outline()
            .selected(true)
            .bg(theme.foreground)
            .text_color(theme.background)
            .font_semibold()
    } else {
        button.outline().selected(false)
    }
}
