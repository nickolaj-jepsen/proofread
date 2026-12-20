//! What becomes of a reply when the forge it goes to is turned off.

use super::*;

const GITHUB: &str = "dev.proofread.github";
const QUESTION: &str = "proofread-plugin-question";
const CONFIRM: &str = "proofread-plugin-question-confirm";

fn turn_off(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::open_plugin_page(window, cx, GITHUB);
    window.click(format!("proofread-plugin-switch-page/{GITHUB}"), cx);
    window.render_frame(cx);
    window.render_frame(cx);
    assert!(window.try_find(QUESTION).is_some());
}

fn is_loaded(cx: &mut TestAppContext, view: &Entity<proofread::Proofread>) -> bool {
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        host.status(GITHUB) == proofread_extensions::PluginStatus::Loaded
    })
}

#[gpui_kit::test]
fn a_reply_that_is_being_sent_is_not_cut_off(cx: &mut TestAppContext) {
    let (github, _environment, handle, view) = reviewer_with_account(cx);
    start_reply(cx, handle, REPLY);
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    // Nothing is sent before the test lets its executor run.
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-enter", cx)
    })
    .expect("send it");
    cx.update_window(handle, |_, window, cx| {
        turn_off(window, cx);
        assert_eq!(
            label_of(window, "proofread-plugin-question-blocked").as_deref(),
            Some("A reply is being sent through it. Wait until that is done.")
        );
        window.click(CONFIRM, cx);
    })
    .expect("try it");
    assert!(is_loaded(cx, &view));
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-plugin-question-blocked")
            .is_none()
    });
    assert_eq!(github.writes().len(), 1);
    cx.update_window(handle, |_, window, cx| window.click(CONFIRM, cx))
        .expect("it can be answered now");
    cx.run_until_parked();
    assert!(!is_loaded(cx, &view));
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_reply_that_cannot_be_saved_keeps_its_forge_on(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;

    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    let environment = Environment::new(github.url());
    let (handle, view) = open_persistent(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });
    open_reply(cx, handle);
    let drafts = environment.directory.path().join("state/drafts");
    std::fs::create_dir_all(&drafts).expect("the drafts folder");
    let set_mode = |mode| {
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&drafts, permissions).expect("change the mode");
    };
    set_mode(0o555);
    type_text(cx, handle, REPLY);

    cx.update_window(handle, |_, window, cx| {
        turn_off(window, cx);
        window.click(CONFIRM, cx);
    })
    .expect("turn it off");
    settle_until(cx, handle, |window| window.try_find(QUESTION).is_none());
    assert!(is_loaded(cx, &view));
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            support::plugin_page_says(window, "problem", GITHUB).as_deref(),
            Some("What you are writing could not be saved, so the plugin was left as it is.")
        );
    })
    .unwrap();

    set_mode(0o755);
    cx.update_window(handle, |_, window, cx| {
        support::close_settings(window, cx);
        turn_off(window, cx);
        window.click(CONFIRM, cx);
    })
    .expect("turn it off");
    settle_until(cx, handle, |window| window.try_find(QUESTION).is_none());
    assert!(!is_loaded(cx, &view));
    let kept = std::fs::read_dir(&drafts).expect("the drafts").flatten();
    let kept: String = kept
        .filter_map(|file| std::fs::read_to_string(file.path()).ok())
        .collect();
    assert!(kept.contains("the second reader"), "{kept}");
}
