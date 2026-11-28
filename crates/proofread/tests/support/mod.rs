//! Native observations and physical input helpers shared by navigation tests.
pub mod github;
pub mod plugins;

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestWindowExt as _};
use gpui_kit::{App, MouseButton, Role, Window};

#[allow(dead_code)] // Used by navigation, while local_git shares the input helpers.
pub fn assert_highlighted(window: &Window, destination: &str) {
    let item = window.find(destination.to_owned());
    let options = gpui_kit::test::TestQueryExt::find_all_by_role(window, Role::ListBoxOption);
    let option = options
        .iter()
        .find(|option| item.path().starts_with(option.path()))
        .expect("the destination belongs to a standard Command row");
    assert_eq!(
        option.selected(),
        Some(true),
        "the destination is visibly highlighted"
    );
}

#[allow(dead_code)]
pub fn picker_input(window: &mut Window) -> Option<ElementSnapshot> {
    window.try_find("proofread-picker")?;
    let mut inputs = window
        .within("proofread-picker")
        .find_all_by_role(Role::TextInput);
    assert!(inputs.len() <= 1, "one standard Command query input");
    inputs.pop()
}

#[allow(dead_code)]
pub fn click_picker_input(window: &mut Window, cx: &mut App) {
    let center = picker_input(window)
        .expect("the picker query input")
        .bounds()
        .center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}
