//! UI integration tests: the production Proofread window renders its initial
//! workspace in a headless GPUI window.

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};

/// Open the production window through the same entry point the application uses.
fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = cx
        .update(proofread::open)
        .expect("open the production Proofread window");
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

        // The band states the workspace context instead of implying a
        // repository is loaded.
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
        assert_eq!(history.label(), Some("History"));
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

        // Every command in the empty workspace can do its work: opening a real
        // local repository, opening a pull request by its address, opening the
        // bundled sample review, and the plugin sheet. There is no placeholder
        // command.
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
                "Compare branches".to_owned(),
                // The sidebar's own control, at the head of the title bar.
                "Hide the repository sidebar".to_owned(),
                "Open pull request".to_owned(),
                // The history pane's heading and the empty state both offer a
                // repository and the sample; the repository is the first step.
                "Open repository…".to_owned(),
                "Open repository…".to_owned(),
                "Open sample review".to_owned(),
                "Open sample review".to_owned(),
                "Plugins…".to_owned()
            ],
            "the empty workspace offers real repository, comparison and pull request commands, the sample review, and the plugin sheet"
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

        // Opening the sample fills the review and retires its own command; the
        // plugin sheet stays available beside the review.
        window.click("proofread-open-sample", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-open-sample").is_none());
        // The review's own controls (Diff file navigation, line selection) are
        // part of the opened comparison, so the chrome command is asserted by
        // identity rather than by counting every button in the window.
        assert!(window.find("proofread-plugins").visible());
        assert_eq!(window.find("proofread-plugins").label(), Some("Plugins…"));
        assert!(window.find("proofread-commit-subject").visible());
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_host_with_no_state_directory_says_the_work_will_not_be_kept(cx: &mut TestAppContext) {
    cx.update(proofread::init);
    let (handle, _view) = cx
        .update(|cx| {
            proofread::open_without_state_directory(
                proofread::ExtensionSources::in_data_directory(None),
                cx,
            )
        })
        .expect("open the production Proofread window");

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
        window.press("ctrl-q", cx);
    })
    .expect("press the quit key");
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "the window closed");
}
