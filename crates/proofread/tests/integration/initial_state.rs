use crate::support;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

#[gpui_kit::test]
fn opens_with_the_application_title(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let title_bar = window.find("proofread-titlebar");
        assert!(title_bar.visible());
        assert!(title_bar.bounds().size.height > px(0.));

        let title = window.find("proofread-title");
        assert_eq!(title.role(), Some(Role::Heading));
        assert_eq!(title.label(), Some("Proofread"));
        assert!(title.visible());

        let context = window.find("proofread-context");
        assert_eq!(context.role(), Some(Role::Status));
        assert_eq!(context.label(), Some("No repository"));
        assert!(context.visible());
        assert!(context.bounds().top() >= title_bar.bounds().top());
        assert!(context.bounds().bottom() <= title_bar.bounds().bottom());
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn opens_with_a_sidebar_and_empty_list_column_and_main_area(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let title_bar = window.find("proofread-titlebar");
        let history = window.find("proofread-list-column");
        assert_eq!(history.role(), Some(Role::Region));
        assert_eq!(history.label(), Some("Commits"));
        assert!(history.visible());
        assert!(history.bounds().top() >= title_bar.bounds().bottom());

        let history_empty = window.find("proofread-history-empty");
        assert_eq!(history_empty.role(), Some(Role::Group));
        assert_eq!(history_empty.label(), Some("No commits yet"));
        assert!(history_empty.visible());
        assert!(history_empty.bounds().size.width <= history.bounds().size.width);

        let detail = window.find("proofread-main-area");
        assert_eq!(detail.role(), Some(Role::Region));
        assert_eq!(detail.label(), Some("Details"));
        assert!(detail.visible());
        assert!(detail.bounds().top() >= title_bar.bounds().bottom());

        let detail_empty = window.find("proofread-detail-empty");
        assert_eq!(detail_empty.role(), Some(Role::Group));
        assert_eq!(detail_empty.label(), Some("No commit selected"));
        assert!(detail_empty.visible());
        assert!(detail_empty.bounds().size.width <= detail.bounds().size.width);
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn offers_only_real_commands_and_hides_the_sample_action_once_opened(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let buttons = window.find_all_by_role(Role::Button);
        let mut labels: Vec<String> = buttons
            .iter()
            .filter(|button| button.visible())
            .map(|button| button.label().unwrap_or_default().to_string())
            .collect();
        labels.sort();
        assert_eq!(
            labels,
            vec![
                "Commands".to_owned(),
                "Hide the repository sidebar".to_owned(),
                "Open repository…".to_owned(),
                "Open sample review".to_owned(),
                "Remote repository…".to_owned(),
                "Reviews".to_owned(),
                format!("Settings ({})", proofread_keys::written("Ctrl+,")),
            ],
            "the empty workspace offers a repository, the review picker, the sample review in its empty state, the palette and the settings"
        );

        for role in [
            Role::MenuItem,
            Role::MenuBar,
            Role::CheckBox,
            Role::ComboBox,
        ] {
            assert_eq!(
                window.find_all_by_role(role).len(),
                0,
                "no {role:?} control belongs in the initial workspace"
            );
        }

        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        assert_eq!(
            support::command_label(window, cx, "sample", "open-sample").as_deref(),
            Some("Open sample review · Unavailable: The sample review is already open.")
        );
        assert_eq!(
            support::command_label(window, cx, "plugins", "plugins").as_deref(),
            Some("Plugins…")
        );
        assert!(window.find("proofread-commit-subject").visible());
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_host_with_no_state_directory_says_the_work_will_not_be_kept(cx: &mut TestAppContext) {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(
        cx,
        support::Entry::NoStateDirectory(proofread::ExtensionSources::in_data_directory(None)),
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = window.find("proofread-state-unavailable");
        assert!(notice.visible());
        assert!(
            notice
                .label()
                .is_some_and(|label| label.contains("will not be kept")),
            "{:?}",
            notice.label()
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn ctrl_q_closes_the_window_as_its_close_button_would(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-q", cx);
    })
    .expect("press the quit key");
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "the window closed");
}
