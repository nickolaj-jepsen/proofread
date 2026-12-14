//! A switch between a few options, and how its chosen option reads: filled
//! with the text colour, its words in the background colour and heavier, as
//! the boards draw a segmented switch.
//!
//! A switch is the Kit's toggle group, one option checked: the group is a
//! toolbar of toggle buttons to assistive technology and each option says for
//! itself whether it is pressed. The Kit fills a checked toggle with the same
//! accent it gives a toggle under the pointer, which is too little to see at a
//! glance and says nothing a hover does not, so [`option`] fills the chosen one
//! here. Its words are heavier, so the choice is not by colour alone. The
//! element around a switch is [`keeps_keyboard`]'s, so a press on an option
//! leaves the keyboard where the reviewer had it.
//!
//! The verdicts of the Finish review panel are buttons, not toggles: each
//! carries its key and an action's tooltip, which a toggle has no place for.
//! [`chosen`] draws their chosen one the same way.

use gpui_kit::InteractiveElement;
use gpui_kit::Styled as _;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, Toggle};

/// `toggle` as one option of a switch: checked, and drawn as the chosen one,
/// when it is.
///
/// An option is outlined and worded as the outline buttons it stands beside
/// are, so a bar of both reads as one row of controls, and it has a button's
/// room around its words: the Kit sizes a toggle for an icon.
pub fn option(toggle: Toggle, is_chosen: bool, theme: &Theme) -> Toggle {
    let toggle = toggle.checked(is_chosen).px_1p5().border_color(theme.input);
    if is_chosen {
        toggle
            .bg(theme.foreground)
            .text_color(theme.background)
            .font_semibold()
    } else {
        toggle.text_color(theme.button_foreground)
    }
}

/// Which option a press in a switch chose, from the checks its group reports.
///
/// The Kit's single-choice group clears the checked option when it is pressed
/// again. A switch always has a choice, so that press chooses nothing.
pub fn pressed(checks: &[bool]) -> Option<usize> {
    checks.iter().position(|checked| *checked)
}

/// `around` a switch, keeping a press on one of its options from taking the
/// keyboard.
///
/// The Kit's button does not take the keyboard when it is pressed; its toggle
/// does. A reviewer who flips a switch with the pointer is still reading with
/// the keyboard where it was, in the file list or the diff, so the press is
/// kept from moving it. Tab still reaches every option.
pub fn keeps_keyboard<E: InteractiveElement>(around: E) -> E {
    around.capture_any_mouse_down(|_, window, _| window.prevent_default())
}

/// `button` drawn as the chosen option of its switch, or as one of the others.
pub fn chosen(button: Button, is_chosen: bool, theme: &Theme) -> Button {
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

#[cfg(test)]
mod tests {
    use super::pressed;

    #[test]
    fn pressing_the_chosen_option_again_chooses_nothing() {
        assert_eq!(pressed(&[false, true, false]), Some(1));
        assert_eq!(
            pressed(&[false, false, false]),
            None,
            "the group cleared the option that was pressed again"
        );
    }
}
