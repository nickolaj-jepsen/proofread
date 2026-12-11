//! UI integration tests: the production review workspace is a real resizable
//! split with comfortable proportions, usable minima, and pane-owned geometry.

use gpui_kit::component::Theme;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, TestAppContext, Window, point, px, size};

use crate::support;

/// Open the production window through the same entry point the application uses.
fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

/// The resolved width of a pane, by its production element id.
fn pane_width(window: &Window, pane_id: &'static str) -> Pixels {
    window.find(pane_id).bounds().size.width
}

/// The divider between two regions: `0` is the sidebar's, `1` the list column's.
const SIDEBAR_DIVIDER: usize = 0;
const LIST_DIVIDER: usize = 1;

/// Whether a region is drawn with room, not merely present.
fn region_shown(window: &mut Window, id: &'static str) -> bool {
    window
        .try_find(id)
        .is_some_and(|region| region.visible() && region.bounds().size.width > px(1.))
}

#[gpui_kit::test]
fn dragging_the_list_columns_divider_resizes_it_and_the_main_area(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let sidebar_before = pane_width(window, "proofread-sidebar");
        let list_before = pane_width(window, "proofread-list-column");
        let main_before = pane_width(window, "proofread-main-area");
        assert!(
            main_before > list_before,
            "the main area takes the surplus width: {main_before:?} vs {list_before:?}"
        );

        let divider = window.find(("resizable-handle", LIST_DIVIDER));
        assert!(divider.visible(), "the list column has a draggable divider");
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);

        let list_after = pane_width(window, "proofread-list-column");
        let main_after = pane_width(window, "proofread-main-area");
        assert!(
            list_after.as_f32() > list_before.as_f32() + 100.,
            "dragging the divider right widens the list column: {list_after:?} vs {list_before:?}"
        );
        assert!(
            main_after.as_f32() < main_before.as_f32() - 100.,
            "the main area gives up the dragged width: {main_after:?} vs {main_before:?}"
        );
        assert!(
            (pane_width(window, "proofread-sidebar").as_f32() - sidebar_before.as_f32()).abs() < 2.,
            "the sidebar keeps its width while the list column is dragged"
        );
        let total_before = list_before.as_f32() + main_before.as_f32();
        let total_after = list_after.as_f32() + main_after.as_f32();
        assert!(
            (total_after - total_before).abs() < 2.,
            "the split keeps filling the same width: {total_after} vs {total_before}"
        );

        // The divider's position is retained by rendering, not recomputed.
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            pane_width(window, "proofread-list-column"),
            list_after,
            "the divider holds its position across normal frames"
        );
        assert_eq!(pane_width(window, "proofread-main-area"), main_after);

        // Dragging back hands the width to the main area again.
        let divider = window.find(("resizable-handle", LIST_DIVIDER));
        let start = divider.bounds().center();
        window.drag(start, point(start.x - px(80.), start.y), cx);
        window.render_frame(cx);
        assert!(
            pane_width(window, "proofread-list-column").as_f32() < list_after.as_f32() - 60.,
            "dragging the divider left narrows the list column again"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn dragging_the_sidebars_divider_trades_width_with_the_list_column(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let sidebar_before = pane_width(window, "proofread-sidebar");
        let list_before = pane_width(window, "proofread-list-column");
        let main_before = pane_width(window, "proofread-main-area");

        let divider = window.find(("resizable-handle", SIDEBAR_DIVIDER));
        assert!(divider.visible(), "the sidebar has a draggable divider");
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(40.), start.y), cx);
        window.render_frame(cx);

        let sidebar_after = pane_width(window, "proofread-sidebar");
        let list_after = pane_width(window, "proofread-list-column");
        assert!(
            sidebar_after.as_f32() > sidebar_before.as_f32() + 30.,
            "dragging the divider right widens the sidebar: {sidebar_after:?} vs {sidebar_before:?}"
        );
        assert!(
            list_after.as_f32() < list_before.as_f32() - 30.,
            "the list column beside it gives up the width: {list_after:?} vs {list_before:?}"
        );
        assert!(
            (pane_width(window, "proofread-main-area").as_f32() - main_before.as_f32()).abs() < 2.,
            "the main area keeps its width while the sidebar is dragged"
        );
    })
    .expect("render the Proofread window");
}

/// Bring back the sidebar a narrow repository view collapses, as a reviewer
/// does with Ctrl+B, so that all three regions are measured side by side.
fn show_sidebar(window: &mut Window, cx: &mut gpui_kit::App) {
    if !region_shown(window, "proofread-sidebar") {
        window.press("ctrl-b", cx);
        window.render_frame(cx);
    }
}

/// The production window minimum keeps every region useful: no header is
/// clipped, the regions sit side by side without overlapping, each respects its
/// declared minimum, and nothing asks the window as a whole to scroll.
fn assert_workspace_usable(window: &Window) {
    let rem = window.rem_size();
    let viewport = window.viewport_size();

    let sidebar = window.find("proofread-sidebar");
    let list = window.find("proofread-list-column");
    let main = window.find("proofread-main-area");
    assert!(
        sidebar.bounds().size.width >= proofread::SIDEBAR_MIN_WIDTH.to_pixels(rem) - px(1.),
        "the sidebar keeps its usable minimum: {:?} at {rem:?}",
        sidebar.bounds().size.width
    );
    assert!(
        list.bounds().size.width >= proofread::HISTORY_MIN_WIDTH.to_pixels(rem) - px(1.),
        "the list column keeps its usable minimum: {:?} at {rem:?}",
        list.bounds().size.width
    );
    assert!(
        main.bounds().size.width >= proofread::DETAIL_MIN_WIDTH.to_pixels(rem) - px(1.),
        "the main area keeps its usable minimum: {:?} at {rem:?}",
        main.bounds().size.width
    );
    assert!(
        sidebar.bounds().right() <= list.bounds().left() + px(1.),
        "the sidebar is not drawn over the list column"
    );
    assert!(
        list.bounds().right() <= main.bounds().left() + px(1.),
        "the list column is not drawn over the main area"
    );
    assert!(
        main.bounds().right() <= viewport.width + px(1.),
        "the regions stay inside the window: {:?} vs {viewport:?}",
        main.bounds().right()
    );
    assert!(
        main.bounds().bottom() <= viewport.height + px(1.),
        "the workspace fits the window height instead of scrolling it"
    );

    for (pane_id, header_id, empty_id) in [
        (
            "proofread-list-column",
            "proofread-list-column-header",
            "proofread-history-empty",
        ),
        (
            "proofread-main-area",
            "proofread-main-area-header",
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
fn minimum_window_size_keeps_every_region_usable_when_zoomed(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    assert_eq!(
        minimum,
        // 57 by 35 rem at the 12 px base font.
        size(px(684.), px(420.)),
        "the default minimum window keeps the sidebar, the list column and the main area side by side"
    );
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        show_sidebar(window, cx);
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
            show_sidebar(window, cx);
            assert_workspace_usable(window);
        })
        .expect("render the window after the change");
    }
}

#[gpui_kit::test]
fn keyboard_focus_belongs_to_a_region_and_moves_between_them(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        // The workspace opens with an explicit keyboard owner: the list column,
        // which is where reviewing starts.
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "the list column owns keyboard focus when the workspace opens"
        );
        assert_eq!(window.find("proofread-sidebar").focused(), Some(false));
        assert_eq!(window.find("proofread-main-area").focused(), Some(false));

        // Every region is a tab stop, in reading order: sidebar, list column,
        // main area. The keyboard reaches each without a pointer.
        window.press("shift-tab", cx);
        assert_eq!(
            window.find("proofread-sidebar").focused(),
            Some(true),
            "shift-tab moves focus to the sidebar"
        );
        window.press("tab", cx);
        assert_eq!(window.find("proofread-list-column").focused(), Some(true));
        window.press("tab", cx);
        assert_eq!(
            window.find("proofread-main-area").focused(),
            Some(true),
            "tab moves focus on to the main area"
        );
        assert_eq!(window.find("proofread-list-column").focused(), Some(false));

        window.press("shift-tab", cx);
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "shift-tab returns focus to the list column"
        );

        // Pointer focus is explicit too.
        window.click("proofread-main-area", cx);
        assert_eq!(
            window.find("proofread-main-area").focused(),
            Some(true),
            "clicking a region focuses that region"
        );
        window.click("proofread-sidebar", cx);
        assert_eq!(window.find("proofread-sidebar").focused(), Some(true));
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn every_region_has_an_accessible_name(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for (id, name) in [
            ("proofread-sidebar", "Repository sidebar"),
            ("proofread-list-column", "Commits"),
            ("proofread-main-area", "Details"),
        ] {
            let region = window.find(id);
            assert_eq!(region.role(), Some(gpui_kit::Role::Region), "{id}");
            assert_eq!(region.label(), Some(name), "{id}");
        }
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn ctrl_b_and_a_control_hide_and_show_the_sidebar(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(region_shown(window, "proofread-sidebar"));
        let main_with_sidebar = pane_width(window, "proofread-main-area");
        assert_eq!(
            window.find("proofread-sidebar-toggle").label(),
            Some("Hide the repository sidebar")
        );

        window.press("ctrl-b", cx);
        window.render_frame(cx);
        assert!(
            !region_shown(window, "proofread-sidebar"),
            "Ctrl+B hides the sidebar"
        );
        assert!(
            pane_width(window, "proofread-main-area") > main_with_sidebar,
            "the room the sidebar had goes to the main area"
        );
        assert_eq!(
            window.find("proofread-sidebar-toggle").label(),
            Some("Show the repository sidebar"),
            "the control says what it will do"
        );

        window.click("proofread-sidebar-toggle", cx);
        window.render_frame(cx);
        assert!(
            region_shown(window, "proofread-sidebar"),
            "the control shows the sidebar again"
        );
        assert_eq!(pane_width(window, "proofread-main-area"), main_with_sidebar);

        window.click("proofread-sidebar-toggle", cx);
        window.render_frame(cx);
        assert!(
            !region_shown(window, "proofread-sidebar"),
            "the control hides it too"
        );
        window.press("ctrl-b", cx);
        window.render_frame(cx);
        assert!(
            region_shown(window, "proofread-sidebar"),
            "Ctrl+B shows it again"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn hiding_the_sidebar_does_not_strand_the_keyboard(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-sidebar", cx);
        assert_eq!(window.find("proofread-sidebar").focused(), Some(true));

        window.press("ctrl-b", cx);
        window.render_frame(cx);
        assert!(!region_shown(window, "proofread-sidebar"));
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "focus is still in a region that is on screen"
        );
    })
    .expect("render the Proofread window");
}

/// A real repository with `main` checked out and `topic` one commit ahead of
/// it, adding a file deep enough that its path takes room in the diff bar.
struct TopicRepository {
    dir: tempfile::TempDir,
}

fn topic_repository() -> TopicRepository {
    let dir = tempfile::TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let commit = |reference: &str, message: &str, parents: &[&git2::Commit<'_>]| {
        let mut index = repository.index().expect("an index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage");
        index.write().expect("write the index");
        let tree = repository
            .find_tree(index.write_tree().expect("a tree"))
            .expect("the tree");
        repository
            .commit(
                Some(reference),
                &signature,
                &signature,
                message,
                &tree,
                parents,
            )
            .expect("a commit")
    };
    std::fs::write(dir.path().join("README.md"), "parser\n").expect("a fixture file");
    let root = commit("HEAD", "Open the workspace", &[]);
    let root = repository.find_commit(root).expect("the root");
    let deep = dir.path().join("crates/parser/tests");
    std::fs::create_dir_all(&deep).expect("a fixture directory");
    std::fs::write(deep.join("parse.rs"), "// cover empty and quoted input\n")
        .expect("a fixture file");
    commit(
        "refs/heads/topic",
        "test(parser): cover empty and quoted input",
        &[&root],
    );
    drop(root);
    drop(repository);
    TopicRepository { dir }
}

/// Run queued work until `done` observes the expected state.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut Window, &mut gpui_kit::App) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window, cx)
            })
            .expect("render the Proofread window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the workspace did not reach the expected state within 30 s");
}

/// Open the repository at `size` and wait for its history.
fn open_topic_repository(
    cx: &mut TestAppContext,
    fixture: &TopicRepository,
    size: gpui_kit::Size<Pixels>,
) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.simulate_window_resize(handle, size);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.dir.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(gpui_kit::Role::ListItem).len() >= 2
    });
    handle
}

/// Start the review of `topic` into `main` through the title bar's picker.
fn review_topic(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    for row in [
        "proofread-branch-target/refs/heads/main",
        "proofread-branch-feature/refs/heads/topic",
    ] {
        settle_until(cx, handle, |window, _| window.try_find(row).is_some());
        cx.update_window(handle, |_, window, cx| {
            window.click(row, cx);
            window.render_frame(cx);
        })
        .expect("choose a branch");
    }
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-file-indicator")
            .and_then(|indicator| indicator.label().map(str::to_owned))
            .as_deref()
            == Some("File 1 of 1")
    });
}

/// Every button of the diff bar sits on one row inside it: none is pushed to a
/// second line and none is cut off at its end.
fn assert_diff_bar_on_one_row(window: &Window, context: &str) {
    let bar = window.find("proofread-detail-caption").bounds();
    let buttons: Vec<_> = window
        .find_all_by_role(gpui_kit::Role::Button)
        .into_iter()
        .filter(|button| button.visible() && bar.intersects(&button.bounds()))
        .collect();
    assert!(
        buttons.len() >= 3,
        "{context}: the diff bar has its controls: {}",
        buttons.len()
    );
    let row = buttons[0].bounds().center().y;
    for button in &buttons {
        let bounds = button.bounds();
        assert!(
            (bounds.center().y - row).abs() <= px(2.),
            "{context}: {:?} sits on the bar's one row: {bounds:?} vs a centre at {row:?}",
            button.label()
        );
        assert!(
            bounds.left() >= bar.left() - px(1.) && bounds.right() <= bar.right() + px(1.),
            "{context}: {:?} is inside the bar: {bounds:?} vs {bar:?}",
            button.label()
        );
    }
}

#[gpui_kit::test]
fn at_1000_by_700_the_diff_bar_keeps_its_controls_on_one_row(cx: &mut TestAppContext) {
    let fixture = topic_repository();
    let handle = open_topic_repository(cx, &fixture, size(px(1000.), px(700.)));
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-detail-caption").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_diff_bar_on_one_row(window, "a commit in the repository view");
    })
    .expect("render the repository view");

    review_topic(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert_diff_bar_on_one_row(window, "a branch review");
        // The switches the bar has no room for are still one click away.
        assert!(
            window.try_find("proofread-diff-layout-split").is_some()
                || window.try_find("proofread-diff-view-menu").is_some(),
            "the diff layout stays reachable from the bar"
        );
    })
    .expect("render the branch review");
}

/// Resizing changes where choices live, not which ones the reviewer made.
#[gpui_kit::test]
fn the_diff_switches_stay_inline_until_the_bar_needs_the_view_menu(cx: &mut TestAppContext) {
    let fixture = topic_repository();
    let normal = size(px(1260.), px(675.));
    let handle = open_topic_repository(cx, &fixture, normal);
    review_topic(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        if !region_shown(window, "proofread-sidebar") {
            window.press("ctrl-b", cx);
            window.render_frame(cx);
        }
        assert!(region_shown(window, "proofread-sidebar"));
        assert!(window.try_find("proofread-diff-view-menu").is_none());
        window.click("proofread-files-view-single", cx);
        assert_eq!(
            window.find("proofread-files-view-single").checked(),
            Some(true)
        );
        assert_diff_bar_on_one_row(window, "the default window");
        // Keep the file list beside the diff; a hidden list has its own More menu.
        window.press("ctrl-b", cx);
        window.simulate_next_frame(cx);
    })
    .unwrap();

    cx.simulate_window_resize(handle, size(px(880.), px(700.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.simulate_next_frame(cx) > 0,
            "folding must schedule its own redraw"
        );
        window.render_frame(cx);
        assert_diff_bar_on_one_row(window, "the narrower pane");
        assert!(support::is_chosen(window, "proofread-files-view-single"));
        assert!(window.try_find("proofread-files-view-single").is_none());
        window.click("proofread-diff-view-menu", cx);
        assert!(window.find_by_label("How files are shown · O").visible());
        assert!(window.find_by_label("Diff layout · V").visible());
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.simulate_window_resize(handle, normal);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.simulate_next_frame(cx) > 0,
            "expanding must schedule its own redraw"
        );
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-files-view-continuous").checked(),
            Some(true)
        );
        assert!(window.try_find("proofread-diff-view-menu").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn below_1100_px_the_repository_view_collapses_its_sidebar(cx: &mut TestAppContext) {
    let fixture = topic_repository();
    let handle = open_topic_repository(cx, &fixture, size(px(1050.), px(700.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !region_shown(window, "proofread-sidebar"),
            "at 1050 px the repository view gives the sidebar's room to the diff"
        );
        assert_eq!(
            window.find("proofread-sidebar-toggle").label(),
            Some("Show the repository sidebar"),
            "the control says the sidebar can be shown"
        );
        window.press("ctrl-b", cx);
        window.render_frame(cx);
        assert!(
            region_shown(window, "proofread-sidebar"),
            "Ctrl+B brings it back in the narrow window"
        );
    })
    .expect("render the narrow repository view");

    cx.simulate_window_resize(handle, size(px(1300.), px(800.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            region_shown(window, "proofread-sidebar"),
            "a wide window shows the sidebar"
        );
    })
    .expect("render the wide repository view");
    cx.simulate_window_resize(handle, size(px(1050.), px(700.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !region_shown(window, "proofread-sidebar"),
            "narrowing the window again collapses it again"
        );
    })
    .expect("render the narrowed repository view");
}

#[gpui_kit::test]
fn the_review_headers_buttons_are_at_least_the_small_tier(cx: &mut TestAppContext) {
    let fixture = topic_repository();
    let handle = open_topic_repository(cx, &fixture, size(px(1400.), px(880.)));
    review_topic(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // The Kit's small tier is a button one and a half rems high.
        let small = window.rem_size() * 1.5;
        for region in ["proofread-review-header", "proofread-detail-caption"] {
            let area = window.find(region).bounds();
            let buttons: Vec<_> = window
                .find_all_by_role(gpui_kit::Role::Button)
                .into_iter()
                .filter(|button| button.visible() && area.intersects(&button.bounds()))
                .collect();
            assert!(!buttons.is_empty(), "{region} has buttons");
            for button in buttons {
                assert!(
                    button.bounds().size.height >= small - px(0.5),
                    "{region}: {:?} is at least the small tier's height: {:?} < {small:?}",
                    button.label(),
                    button.bounds().size.height
                );
            }
        }
    })
    .expect("render the branch review");
}
