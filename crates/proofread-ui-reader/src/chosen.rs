use gpui_kit::InteractiveElement;
use gpui_kit::Styled as _;
use gpui_kit::base::Selectable as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, Toggle};

pub fn option(toggle: Toggle, is_chosen: bool, theme: &Theme) -> Toggle {
    let toggle = toggle.checked(is_chosen).px_1p5().border_color(theme.input);
    if is_chosen {
        toggle
            .bg(theme.foreground.opacity(0.1))
            .text_color(theme.foreground)
            .font_semibold()
    } else {
        toggle.text_color(theme.button_foreground)
    }
}

/// The Kit's single-choice group clears the checked option when it is pressed
/// again. A switch always has a choice, so that press chooses nothing.
pub fn pressed(checks: &[bool]) -> Option<usize> {
    checks.iter().position(|checked| *checked)
}

/// The Kit's button does not take the keyboard when it is pressed; its toggle
/// does.
pub fn keeps_keyboard<E: InteractiveElement>(around: E) -> E {
    around.capture_any_mouse_down(|_, window, _| window.prevent_default())
}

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
