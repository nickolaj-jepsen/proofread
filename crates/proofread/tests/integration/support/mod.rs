//! Native observations and physical input helpers shared by the integration tests.
pub mod github;
pub mod plugins;

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestWindowExt as _};
use gpui_kit::{App, MouseButton, Role, Window};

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

pub fn picker_input(window: &mut Window) -> Option<ElementSnapshot> {
    window.try_find("proofread-picker")?;
    let mut inputs = window
        .within("proofread-picker")
        .find_all_by_role(Role::TextInput);
    assert!(inputs.len() <= 1, "one standard Command query input");
    inputs.pop()
}

pub fn click_picker_input(window: &mut Window, cx: &mut App) {
    let center = picker_input(window)
        .expect("the picker query input")
        .bounds()
        .center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

/// Whether the sidebar's worktree row of that name is the selected one: the
/// checkout the window is showing.
#[allow(dead_code)]
pub fn worktree_is_current(window: &Window, name: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-worktree/{name}"))
        .is_some_and(|row| row.selected() == Some(true))
}

/// Whether the sidebar marks that full reference name (`refs/heads/topic`,
/// `refs/remotes/origin/topic`) as the history being shown.
#[allow(dead_code)]
pub fn is_inspecting(window: &Window, full_name: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-ref/{full_name}"))
        .is_some_and(|row| row.selected() == Some(true))
}

/// Whether the sidebar's All commits row is the selected one: no ref is being
/// inspected.
#[allow(dead_code)]
pub fn all_commits_selected(window: &Window) -> bool {
    window
        .try_find("proofread-sidebar-all-commits")
        .is_some_and(|row| row.selected() == Some(true))
}
