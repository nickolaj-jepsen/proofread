//! UI integration tests: the production Proofread window renders its initial
//! state in a headless GPUI window.

use gpui_kit::test::TestWindowExt as _;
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
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn opens_with_no_repository_open(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let title_bar = window.find("proofread-titlebar");
        let initial_state = window.find("proofread-initial-state");
        assert_eq!(initial_state.role(), Some(Role::Group));
        assert_eq!(initial_state.label(), Some("No repository open"));
        assert!(initial_state.visible());
        assert!(initial_state.bounds().size.width > px(0.));
        assert!(initial_state.bounds().top() >= title_bar.bounds().bottom());
    })
    .expect("render the Proofread window");
}
