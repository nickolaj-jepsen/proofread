//! UI integration tests: the production review workspace is a real resizable
//! split with comfortable proportions, usable minima, and pane-owned geometry.

use gpui_kit::component::Theme;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, TestAppContext, Window, point, px, size};

/// Open the production window through the same entry point the application uses.
fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = cx
        .update(proofread::open)
        .expect("open the production Proofread window");
    handle
}

/// The resolved width of a pane, by its production element id.
fn pane_width(window: &Window, pane_id: &'static str) -> Pixels {
    window.find(pane_id).bounds().size.width
}

#[gpui_kit::test]
fn dragging_the_divider_resizes_the_panes_and_keeps_its_position(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let history_before = pane_width(window, "proofread-history-pane");
        let detail_before = pane_width(window, "proofread-detail-pane");
        assert!(
            detail_before > history_before,
            "the detail pane takes the surplus width: {detail_before:?} vs {history_before:?}"
        );

        let divider = window.find(("resizable-handle", 0_usize));
        assert!(divider.visible(), "the split has a draggable divider");
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);

        let history_after = pane_width(window, "proofread-history-pane");
        let detail_after = pane_width(window, "proofread-detail-pane");
        assert!(
            history_after.as_f32() > history_before.as_f32() + 100.,
            "dragging the divider right widens history: {history_after:?} vs {history_before:?}"
        );
        assert!(
            detail_after.as_f32() < detail_before.as_f32() - 100.,
            "the detail pane gives up the dragged width: {detail_after:?} vs {detail_before:?}"
        );
        let total_before = history_before.as_f32() + detail_before.as_f32();
        let total_after = history_after.as_f32() + detail_after.as_f32();
        assert!(
            (total_after - total_before).abs() < 2.,
            "the split keeps filling the same width: {total_after} vs {total_before}"
        );

        // The divider's position is retained by rendering, not recomputed.
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            pane_width(window, "proofread-history-pane"),
            history_after,
            "the divider holds its position across normal frames"
        );
        assert_eq!(pane_width(window, "proofread-detail-pane"), detail_after);

        // Dragging back hands the width to the detail pane again.
        let divider = window.find(("resizable-handle", 0_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x - px(80.), start.y), cx);
        window.render_frame(cx);
        assert!(
            pane_width(window, "proofread-history-pane").as_f32() < history_after.as_f32() - 60.,
            "dragging the divider left narrows history again"
        );
    })
    .expect("render the Proofread window");
}

/// The production window minimum keeps both panes useful: neither header is
/// clipped, both panes respect their declared minima, and nothing asks the
/// window as a whole to scroll.
fn assert_workspace_usable(window: &Window) {
    let rem = window.rem_size();
    let viewport = window.viewport_size();

    let history = window.find("proofread-history-pane");
    let detail = window.find("proofread-detail-pane");
    assert!(
        history.bounds().size.width >= proofread::HISTORY_MIN_WIDTH.to_pixels(rem),
        "history keeps its usable minimum: {:?} at {rem:?}",
        history.bounds().size.width
    );
    assert!(
        detail.bounds().size.width >= proofread::DETAIL_MIN_WIDTH.to_pixels(rem),
        "detail keeps its usable minimum: {:?} at {rem:?}",
        detail.bounds().size.width
    );
    assert!(
        detail.bounds().right() <= viewport.width + px(1.),
        "the panes stay inside the window: {:?} vs {viewport:?}",
        detail.bounds().right()
    );
    assert!(
        detail.bounds().bottom() <= viewport.height + px(1.),
        "the workspace fits the window height instead of scrolling it"
    );

    for (pane_id, header_id, empty_id) in [
        (
            "proofread-history-pane",
            "proofread-history-header",
            "proofread-history-empty",
        ),
        (
            "proofread-detail-pane",
            "proofread-detail-header",
            "proofread-detail-empty",
        ),
    ] {
        let pane = window.find(pane_id).bounds();
        let header = window.find(header_id);
        assert!(header.visible(), "{header_id} is visible");
        assert!(
            header.bounds().left() >= pane.left(),
            "{header_id} starts inside its pane"
        );
        assert!(
            header.bounds().right() <= pane.right(),
            "{header_id} ends inside its pane"
        );
        assert!(header.bounds().top() >= pane.top());
        assert!(header.bounds().bottom() <= pane.bottom());
        assert!(window.find(empty_id).visible(), "{empty_id} is visible");
    }
}

#[gpui_kit::test]
fn minimum_window_size_keeps_both_panes_usable_when_zoomed(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    assert_eq!(
        minimum,
        size(px(600.), px(450.)),
        "the default minimum window is comfortable at the default base font"
    );
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_workspace_usable(window);
    })
    .expect("render the minimum-size Proofread window");

    // The theme's base font is the application's zoom axis: every rem-based
    // size, pane minimum, and the window minimum follow it together.
    cx.update(|cx| Theme::update(cx, |theme| theme.font_size = px(20.)));
    let zoomed_minimum = cx.update(|cx| proofread::min_window_size(cx));
    assert!(
        zoomed_minimum.width > minimum.width && zoomed_minimum.height > minimum.height,
        "the minimum window follows the zoomed scale: {zoomed_minimum:?} vs {minimum:?}"
    );

    cx.simulate_window_resize(handle, zoomed_minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.rem_size(),
            px(20.),
            "the zoomed base font reaches the window"
        );
        assert_workspace_usable(window);
    })
    .expect("render the zoomed Proofread window");
}

#[gpui_kit::test]
fn the_window_follows_light_and_dark_and_keeps_its_zoom_across_a_change(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    assert!(
        cx.update(|cx| !Theme::global(cx).is_dark()),
        "the headless system shows the light appearance, and the window follows it"
    );

    // The window follows the system through the Kit's theme mode, so a change
    // while running is a mode change. Zoom the interface first: the change must
    // neither reset the zoom nor leave the workspace unusable.
    cx.update(|cx| Theme::update(cx, |theme| theme.font_size = px(20.)));
    for dark in [true, false, true] {
        cx.update(|cx| {
            let appearance = if dark {
                gpui_kit::WindowAppearance::Dark
            } else {
                gpui_kit::WindowAppearance::Light
            };
            Theme::change(appearance, None, cx);
        });
        assert_eq!(cx.update(|cx| Theme::global(cx).is_dark()), dark);
        let zoomed_minimum = cx.update(|cx| proofread::min_window_size(cx));
        assert!(
            zoomed_minimum.width > minimum.width,
            "the zoom survives the change: {zoomed_minimum:?} vs {minimum:?}"
        );
        cx.simulate_window_resize(handle, zoomed_minimum);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.rem_size(), px(20.));
            assert_workspace_usable(window);
        })
        .expect("render the window after the change");
    }
}

#[gpui_kit::test]
fn keyboard_focus_belongs_to_a_pane_and_moves_between_them(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // The workspace opens with an explicit keyboard owner: the history
        // pane, which is where reviewing starts.
        assert_eq!(
            window.find("proofread-history-pane").focused(),
            Some(true),
            "the history pane owns keyboard focus when the workspace opens"
        );
        assert_eq!(window.find("proofread-detail-pane").focused(), Some(false));

        // Both panes are tab stops, so the keyboard can move the focus
        // without a pointer.
        window.press("tab", cx);
        assert_eq!(
            window.find("proofread-detail-pane").focused(),
            Some(true),
            "tab moves focus to the detail pane"
        );
        assert_eq!(window.find("proofread-history-pane").focused(), Some(false));

        window.press("shift-tab", cx);
        assert_eq!(
            window.find("proofread-history-pane").focused(),
            Some(true),
            "shift-tab returns focus to the history pane"
        );

        // Pointer focus is explicit too.
        window.click("proofread-detail-pane", cx);
        assert_eq!(
            window.find("proofread-detail-pane").focused(),
            Some(true),
            "clicking a pane focuses that pane"
        );
    })
    .expect("render the Proofread window");
}
