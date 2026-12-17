//! UI integration tests: the production sample review flow.
//!
//! Every test drives the real Proofread window through its production action,
//! pointer and keyboard input, and asserts the visible result plus the normal
//! owner state. No test sets an entity directly.

use crate::support;
use proofread_ui_repositories::identity as history_identity;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};
use proofread_review::ComparisonId;
use proofread_sample::SampleReview;

/// Whether any rendered element with this accessible label is visible.
///
/// Split mode renders an unchanged line once per side, so a source line can
/// have more than one registration.
fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

/// Open the production window through the same entry point the application uses.
fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

/// The sample catalogue the production action opens; used only to know the
/// expected domain identities and copy.
fn sample() -> SampleReview {
    SampleReview::new()
}

/// The comparison identity of the sample commit at `ix`.
fn commit_id(ix: usize) -> ComparisonId {
    sample().commits()[ix].comparison().id().clone()
}

/// Open the sample review through its production action.
fn open_sample(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.render_frame(cx);
    support::run_command(window, cx, "Open sample review");
    window.render_frame(cx);
    // The Diff component records its viewport on the first paint and lays the
    // rows out again; two frames make the rendered rows observable.
    window.render_frame(cx);
}

#[gpui_kit::test]
fn the_sample_action_opens_a_review_that_says_it_is_sample_data(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some("No repository"),
            "an empty workspace does not claim a repository is open"
        );

        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);

        // The chrome names the sample source and discloses that it is sample
        // data rather than an opened repository.
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        let notice = window.find("proofread-sample-notice");
        assert_eq!(notice.label(), Some("Sample data"));
        assert!(notice.visible());

        // Every sample commit is listed, labelled from its own metadata.
        for commit in sample().commits() {
            let row = window.find(history_identity::commit_row(commit.comparison().id()));
            let metadata = commit.metadata();
            assert_eq!(
                row.label(),
                Some(format!("{} · {}", metadata.short_id(), metadata.subject()).as_str())
            );
            assert_eq!(row.role(), Some(Role::ListItem));
            assert!(row.visible());
        }
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn the_sample_review_opens_from_the_palette_and_has_no_control_in_the_title_bar(
    cx: &mut TestAppContext,
) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-open-sample").is_none(),
            "the title bar holds no button for the sample review"
        );

        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.input("sample", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);

        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        assert!(window.try_find("proofread-picker").is_none());
    })
    .expect("open the sample from the palette");
}

#[gpui_kit::test]
fn a_command_that_cannot_run_now_is_listed_with_the_reason_and_does_not_run(
    cx: &mut TestAppContext,
) {
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("ctrl-k", cx);
        window.render_frame(cx);

        // No repository is open, so a check out has nothing to act on.
        let row = window.find("proofread-command/check-out-branch");
        assert_eq!(
            row.label(),
            Some("Check out branch… · Unavailable: Open a repository first.")
        );
        assert!(
            row.visible(),
            "an unavailable command is listed, not hidden"
        );

        // Choosing it does nothing: the palette stays open.
        window.input("check out", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_some());
        window.press("escape", cx);
        window.render_frame(cx);

        // The sample review, once open, is the one thing that cannot be opened
        // again, and the palette says so.
        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.input("sample", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        window.press("ctrl-k", cx);
        window.render_frame(cx);
        // Narrowed to it, as a reviewer finds it among the review's commands.
        window.input("sample", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-command/open-sample").label(),
            Some("Open sample review · Unavailable: The sample review is already open.")
        );
    })
    .expect("list an unavailable command");
}

/// A source line added by the sample's second commit, unique in the review.
const CHANGED_LINE: &str =
    "use gpui_kit::{App, Application, QuitMode, TitlebarOptions, WindowOptions};";

#[gpui_kit::test]
fn clicking_a_commit_selects_it_and_shows_its_metadata_and_changes(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    let sample = sample();
    let first = &sample.commits()[0];
    let second = &sample.commits()[1];

    cx.update_window(handle, |_, window, cx| {
        open_sample(window, cx);

        // Opening the sample selects its first commit and shows that commit.
        let first_row = window.find(history_identity::commit_row(first.comparison().id()));
        assert_eq!(first_row.selected(), Some(true));
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(first.metadata().subject())
        );
        assert_eq!(
            window.find("proofread-commit-id").label(),
            Some(first.metadata().short_id())
        );

        // Clicking another commit moves the persistent selection, the metadata
        // and the changes together.
        let second_row = history_identity::commit_row(second.comparison().id());
        window.click(second_row.clone(), cx);
        window.render_frame(cx);

        assert_eq!(
            window
                .find(history_identity::commit_row(first.comparison().id()))
                .selected(),
            Some(false)
        );
        assert_eq!(window.find(second_row.clone()).selected(), Some(true));

        let metadata = second.metadata();
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(metadata.subject())
        );
        assert_eq!(
            window.find("proofread-commit-id").label(),
            Some(metadata.short_id())
        );
        assert_eq!(
            window.find("proofread-commit-attribution").label(),
            Some(format!("{} · {}", metadata.author(), metadata.authored_at()).as_str())
        );
        assert_eq!(
            window.find("proofread-commit-message").label(),
            Some(metadata.body())
        );
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some(
                format!(
                    "{} → {}",
                    second.comparison().original().label(),
                    second.comparison().modified().label()
                )
                .as_str()
            )
        );

        // The detail shows the second commit's changes, not the first commit's.
        window.render_frame(cx);
        match support::find_all_by_name(window, CHANGED_LINE).as_slice() {
            [line] => assert!(
                line.visible(),
                "the selected commit's added line is rendered"
            ),
            lines => panic!("one line reads {CHANGED_LINE:?}, not {}", lines.len()),
        }

        // The file navigation starts on the comparison's first file, and the
        // first change of it.
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 3"),
            "each run of changed lines is one change"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn keyboard_navigation_moves_the_persistent_commit_selection(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    let sample = sample();
    let row = |ix: usize| history_identity::commit_row(sample.commits()[ix].comparison().id());
    let subject = |ix: usize| sample.commits()[ix].metadata().subject();

    cx.update_window(handle, |_, window, cx| {
        open_sample(window, cx);

        // Opening the sample leaves the keyboard in the history list, where
        // reviewing starts, and the first commit is selected.
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "the history pane owns focus after the sample action"
        );
        assert_eq!(window.find(row(0)).selected(), Some(true));

        window.press("down", cx);
        assert_eq!(window.find(row(1)).selected(), Some(true));
        assert_eq!(window.find(row(0)).selected(), Some(false));
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject(1))
        );

        window.press("down", cx);
        assert_eq!(window.find(row(2)).selected(), Some(true));
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject(2))
        );

        window.press("up", cx);
        assert_eq!(window.find(row(1)).selected(), Some(true));
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject(1))
        );

        window.press("end", cx);
        let last = sample.commits().len() - 1;
        assert_eq!(window.find(row(last)).selected(), Some(true));
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject(last))
        );

        window.press("home", cx);
        assert_eq!(window.find(row(0)).selected(), Some(true));
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some(subject(0))
        );

        // Going past the ends keeps the end selection instead of wrapping to
        // an unrelated commit.
        window.press("up", cx);
        assert_eq!(window.find(row(0)).selected(), Some(true));
        window.press("end", cx);
        window.press("down", cx);
        assert_eq!(window.find(row(last)).selected(), Some(true));

        // A pointer selection is the starting point for the next key, so the
        // two input paths share one persistent selection.
        window.click(row(1), cx);
        window.render_frame(cx);
        assert_eq!(window.find(row(1)).selected(), Some(true));
        window.press("down", cx);
        assert_eq!(window.find(row(2)).selected(), Some(true));
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn the_sample_command_is_reachable_from_the_keyboard_and_moves_focus_into_the_review(
    cx: &mut TestAppContext,
) {
    let handle = open_proofread(cx);
    let first = commit_id(0);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // The palette is one key away from wherever the keyboard is, and the
        // sample review is a command in it.
        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.input("sample", cx);
        window.render_frame(cx);
        let row = window.find("proofread-command/open-sample");
        assert_eq!(row.label(), Some("Open sample review"));
        window.press("enter", cx);
        window.render_frame(cx);

        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "the keyboard lands in the commit list after the action"
        );
        assert_eq!(
            window.find(history_identity::commit_row(&first)).selected(),
            Some(true)
        );
    })
    .expect("render the Proofread window");
}

/// A source line that only the sample's third commit's first file adds.
const FIRST_FILE_LINE: &str = "pub const HISTORY_MIN_WIDTH: Rems = rems(15.);";
/// A source line that only the third commit's second file has.
const SECOND_FILE_LINE: &str = "const HISTORY_TITLE: &str = \"History\";";
/// A source line inside the second changed group of the third commit's second
/// file.
const SECOND_CHANGE_LINE: &str = "impl Render for Proofread {";
/// The deleted file's first line, visible only once its file is revealed.
const DELETED_FILE_LINE: &str = "# Workspace layout";

#[gpui_kit::test]
fn file_and_change_navigation_reach_the_intended_source(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    // Wide enough for the diff to draw both sides of a split readably.
    cx.simulate_window_resize(handle, gpui_kit::size(px(1600.), px(900.)));
    let third = commit_id(2);

    cx.update_window(handle, |_, window, cx| {
        open_sample(window, cx);
        window.click(history_identity::commit_row(&third), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        // The comparison opens on its first file and first change, and that
        // file's changed source is the rendered content.
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 2")
        );
        assert!(visible_label(window, FIRST_FILE_LINE));

        // Unified is the default: an unchanged source line is drawn once.
        assert_eq!(
            support::find_all_by_name(window, "//! Proofread's application composition boundary.")
                .len(),
            1,
            "unified mode draws an unchanged line once"
        );
        // Split is the reviewer's choice: the line is rendered once per side,
        // side by side on one row.
        support::choose_reading(window, cx, "proofread-diff-layout-split");
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let context_line =
            support::find_all_by_name(window, "//! Proofread's application composition boundary.");
        assert_eq!(
            context_line.len(),
            2,
            "split mode draws the original and modified sides"
        );
        assert!(context_line[0].visible() && context_line[1].visible());
        assert!(
            (context_line[0].bounds().center().y - context_line[1].bounds().center().y).abs()
                < px(1.),
            "the two sides share a row"
        );
        assert!(
            context_line[0].bounds().left() < context_line[1].bounds().left(),
            "the original side sits left of the modified side"
        );

        // Pointer: the next-file button reveals the second file's own source.
        window.click("proofread-next-file", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 4")
        );
        assert!(
            visible_label(window, SECOND_FILE_LINE),
            "revealing a file shows its source, not another file's"
        );
        assert!(
            !visible_label(window, FIRST_FILE_LINE),
            "the previous file's source is no longer in the viewport"
        );

        // Pointer: the next-change button moves within the file and reveals
        // the second changed group.
        support::click_next_change(window, cx);
        window.render_frame(cx);
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 2 of 4")
        );
        assert!(
            visible_label(window, SECOND_CHANGE_LINE),
            "the second changed group's source is visible"
        );

        // Two more changes end the second file; the next one crosses into the
        // third file, a deleted file, whose removed source is what must be shown.
        for _ in 0..2 {
            support::click_next_change(window, cx);
            window.render_frame(cx);
        }
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 4 of 4")
        );
        support::click_next_change(window, cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 3 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 1")
        );
        assert!(
            visible_label(window, DELETED_FILE_LINE),
            "the deleted file's removed source is visible"
        );

        // A disabled end-of-comparison button does nothing.
        support::click_next_change(window, cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 3 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 1")
        );

        // Keyboard: the detail pane's bindings navigate the same positions.
        window.click("proofread-main-area", cx);
        window.press("[", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 4")
        );
        assert!(visible_label(window, SECOND_FILE_LINE));

        window.press("n", cx);
        window.render_frame(cx);
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 2 of 4")
        );
        assert!(visible_label(window, SECOND_CHANGE_LINE));

        window.press("p", cx);
        window.render_frame(cx);
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 4")
        );

        window.press("]", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 3 of 3")
        );
        assert!(visible_label(window, DELETED_FILE_LINE));
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn the_detail_scrolls_without_moving_history_or_the_selection(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    let third = commit_id(2);

    cx.update_window(handle, |_, window, cx| {
        open_sample(window, cx);
        window.click(history_identity::commit_row(&third), cx);
        window.render_frame(cx);
        window.render_frame(cx);

        let row = history_identity::commit_row(&third);
        let row_bounds = window.find(row.clone()).bounds();
        let metadata_bounds = window.find("proofread-commit-metadata").bounds();
        let caption_bounds = window.find("proofread-detail-caption").bounds();
        let subject = window
            .find("proofread-commit-subject")
            .label()
            .map(str::to_owned);
        assert!(visible_label(window, FIRST_FILE_LINE));

        // Wheel input over the comparison moves the Diff component's own
        // viewport, and nothing else.
        window.scroll(
            "diff-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-600.))),
            cx,
        );
        window.render_frame(cx);
        window.render_frame(cx);

        assert!(
            !visible_label(window, FIRST_FILE_LINE),
            "the comparison scrolled away from its first lines"
        );
        assert!(
            visible_label(window, SECOND_CHANGE_LINE),
            "the comparison revealed deeper source"
        );
        assert_eq!(
            window.find(row.clone()).bounds(),
            row_bounds,
            "the history pane did not scroll with the comparison"
        );
        assert_eq!(
            window.find("proofread-commit-metadata").bounds(),
            metadata_bounds,
            "the commit metadata stays put"
        );
        assert_eq!(
            window.find("proofread-detail-caption").bounds(),
            caption_bounds,
            "the comparison caption stays put"
        );
        assert_eq!(
            window.find(row.clone()).selected(),
            Some(true),
            "selection is not lost while scrolling"
        );

        // Scrolling back restores the same content: reading the comparison
        // never mutates it.
        window.scroll(
            "diff-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(600.))),
            cx,
        );
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(visible_label(window, FIRST_FILE_LINE));
        assert_eq!(
            window
                .find("proofread-commit-subject")
                .label()
                .map(str::to_owned),
            subject
        );

        // Selection and its detail survive ordinary re-rendering, and
        // returning to a comparison shows exactly the same content again.
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(window.find(row.clone()).selected(), Some(true));
        window.click(history_identity::commit_row(&commit_id(3)), cx);
        window.render_frame(cx);
        window.click(row.clone(), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(window.find(row).selected(), Some(true));
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3"),
            "the comparison reopens at its first file"
        );
        assert!(visible_label(window, FIRST_FILE_LINE));
        assert_eq!(
            window.find("proofread-commit-message").label(),
            Some(sample().commits()[2].metadata().body()),
            "the message is the same as when it was first shown"
        );
    })
    .expect("render the Proofread window");
}

/// The old workspace manifest line, before the root commit introduced the
/// review crate. It must never be shown as a reviewable original.
const PRE_ROOT_MEMBERS_LINE: &str = "members = [\"crates/proofread-app\"]";
/// The workspace manifest line the root commit introduces.
const ROOT_MEMBERS_LINE: &str = "members = [\"crates/proofread\", \"crates/proofread-app\"]";

#[gpui_kit::test]
fn the_root_sample_commit_is_reviewed_against_a_genuine_empty_baseline(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    let root = sample().commits()[0].comparison().clone();
    assert_eq!(root.original().label(), "Empty baseline");

    cx.update_window(handle, |_, window, cx| {
        open_sample(window, cx);

        // The displayed comparison target is the empty baseline, so both of
        // the root commit's files must be presented as additions of their
        // current content, with no original side at all.
        assert_eq!(
            window.find("proofread-comparison-target").label(),
            Some("Empty baseline → 4f2a1c9")
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 2")
        );
        assert!(
            visible_label(window, ROOT_MEMBERS_LINE),
            "the root commit's manifest content is the reviewable source"
        );
        assert!(
            visible_label(window, "//! Proofread's application composition boundary."),
            "the root commit's added library file is shown"
        );
        assert!(
            !visible_label(window, PRE_ROOT_MEMBERS_LINE),
            "a supposedly empty baseline must not show earlier manifest content"
        );
    })
    .expect("render the Proofread window");
}
