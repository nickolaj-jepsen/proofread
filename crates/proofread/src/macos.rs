use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, Application, Menu, MenuItem, OsAction, SystemMenuType};

use crate::{
    CloseWindow, CompareBranches, GoToFile, MinimizeWindow, NewProofreadWindow, OpenCommandPalette,
    OpenPullRequest, OpenRepository, OpenSettings, QuitProofread, ResetZoom, ShowShortcuts,
    SwitchRepository, SwitchReview, ToggleFullScreen, ToggleSidebar, ZoomIn, ZoomOut, ZoomWindow,
};

pub(super) fn register(application: &Application) {
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            crate::open_user_window(None, None, cx);
        }
        cx.activate(true);
    });
}

pub(super) fn install(cx: &mut App) {
    // `init` binds the keys first: the native menus take their shortcuts from
    // the keymap at the moment they are installed.
    cx.set_menus(menus());
    cx.set_dock_menu(dock_menu());
}

fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Proofread").items([
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Quit Proofread", QuitProofread),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Window", NewProofreadWindow),
            MenuItem::action("Close Window", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("Open Repository…", OpenRepository),
            MenuItem::action("Switch Repository…", SwitchRepository),
            MenuItem::action("Switch Review…", SwitchReview),
            MenuItem::separator(),
            MenuItem::action("Review Pull Request…", OpenPullRequest),
            MenuItem::action("Compare Branches…", CompareBranches),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Commands", OpenCommandPalette),
            MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
            MenuItem::action("Go to File…", GoToFile),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Reset Zoom", ResetZoom),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::action("Toggle Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Help").items([MenuItem::action("Keyboard Shortcuts…", ShowShortcuts)]),
    ]
}

fn dock_menu() -> Vec<MenuItem> {
    vec![
        MenuItem::action("New Window", NewProofreadWindow),
        MenuItem::action("Open Repository…", OpenRepository),
        MenuItem::separator(),
        MenuItem::action("Quit Proofread", QuitProofread),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(items: &[MenuItem]) -> Vec<(String, String)> {
        items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, action, .. } => {
                    Some((name.to_string(), action.name().to_owned()))
                }
                _ => None,
            })
            .collect()
    }

    fn assert_action(menu: &Menu, label: &str, action: &str) {
        let actions = actions(&menu.items);
        assert!(
            actions
                .iter()
                .any(|(name, candidate)| name == label && candidate == action),
            "missing {label:?} -> {action:?} in {actions:?}"
        );
    }

    #[test]
    fn the_menu_bar_uses_the_existing_command_actions() {
        let menus = menus();
        let names: Vec<String> = menus.iter().map(|menu| menu.name.to_string()).collect();
        assert_eq!(
            names,
            ["Proofread", "File", "Edit", "View", "Window", "Help"]
        );

        assert_action(&menus[0], "Settings…", "proofread::OpenSettings");
        assert_action(&menus[0], "Quit Proofread", "proofread::QuitProofread");
        assert_action(&menus[1], "New Window", "proofread::NewProofreadWindow");
        assert_action(&menus[1], "Close Window", "proofread::CloseWindow");
        assert_action(&menus[1], "Open Repository…", "proofread::OpenRepository");
        assert_action(&menus[2], "Undo", "input::Undo");
        assert_action(&menus[2], "Copy", "input::Copy");
        assert_action(&menus[3], "Commands", "proofread::OpenCommandPalette");
        assert_action(&menus[4], "Minimize", "proofread::MinimizeWindow");
        assert_action(&menus[4], "Zoom", "proofread::ZoomWindow");
        assert_action(
            &menus[4],
            "Toggle Full Screen",
            "proofread::ToggleFullScreen",
        );
        assert_action(&menus[5], "Keyboard Shortcuts…", "proofread::ShowShortcuts");
    }

    #[test]
    fn the_dock_menu_can_open_a_window_and_quit() {
        assert_eq!(
            actions(&dock_menu()),
            [
                (
                    "New Window".to_owned(),
                    "proofread::NewProofreadWindow".to_owned()
                ),
                (
                    "Open Repository…".to_owned(),
                    "proofread::OpenRepository".to_owned()
                ),
                (
                    "Quit Proofread".to_owned(),
                    "proofread::QuitProofread".to_owned()
                ),
            ]
        );
    }

    #[gpui_kit::test]
    fn installing_publishes_the_menu_bar(cx: &mut gpui_kit::TestAppContext) {
        cx.update(crate::init);
        cx.update(install);
        let names = cx.update(|cx| {
            cx.get_menus()
                .expect("the test platform keeps the menus")
                .iter()
                .map(|menu| menu.name.to_string())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            names,
            ["Proofread", "File", "Edit", "View", "Window", "Help"]
        );
    }
}
