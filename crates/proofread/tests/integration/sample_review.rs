use crate::support;
use proofread_ui_repositories::identity as history_identity;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};
use proofread_review::ComparisonId;
use proofread_sample::SampleReview;

/// Split mode renders an unchanged line once per side, so a source line can
/// have more than one registration.
fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

fn sample() -> SampleReview {
    SampleReview::new()
}

fn commit_id(ix: usize) -> ComparisonId {
    sample().commits()[ix].comparison().id().clone()
}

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

        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        let notice = window.find("proofread-sample-notice");
        assert_eq!(notice.label(), Some("Sample data"));
        assert!(notice.visible());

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

        window.press("secondary-k", cx);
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
        window.press("secondary-k", cx);
        window.render_frame(cx);

        window.input("check out", cx);
        window.render_frame(cx);
        let row = window.find("proofread-command/check-out-branch");
        assert_eq!(
            row.label(),
            Some("Check out branch… · Unavailable: Open a repository first.")
        );
        assert!(
            row.visible(),
            "an unavailable command is listed, not hidden"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_some());
        window.press("escape", cx);
        window.render_frame(cx);

        window.press("secondary-k", cx);
        window.render_frame(cx);
        window.input("sample", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        window.press("secondary-k", cx);
        window.render_frame(cx);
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

        window.render_frame(cx);
        match support::find_all_by_name(window, CHANGED_LINE).as_slice() {
            [line] => assert!(
                line.visible(),
                "the selected commit's added line is rendered"
            ),
            lines => panic!("one line reads {CHANGED_LINE:?}, not {}", lines.len()),
        }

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

        window.press("up", cx);
        assert_eq!(window.find(row(0)).selected(), Some(true));
        window.press("end", cx);
        window.press("down", cx);
        assert_eq!(window.find(row(last)).selected(), Some(true));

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
        window.press("secondary-k", cx);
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

        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 2")
        );
        assert!(visible_label(window, FIRST_FILE_LINE));

        assert_eq!(
            support::find_all_by_name(window, "//! Proofread's application composition boundary.")
                .len(),
            1,
            "unified mode draws an unchanged line once"
        );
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

        support::next_file(window, cx);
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

        window.click("proofread-main-area", cx);
        window.press("n", cx);
        window.render_frame(cx);
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 2 of 4")
        );
        assert!(
            visible_label(window, SECOND_CHANGE_LINE),
            "the second changed group's source is visible"
        );

        for _ in 0..2 {
            window.press("n", cx);
            window.render_frame(cx);
        }
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 4 of 4")
        );
        window.press("n", cx);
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

        window.press("n", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 3 of 3")
        );
        assert_eq!(
            support::change_indicator(window).as_deref(),
            Some("Change 1 of 1")
        );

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
fn a_pinned_file_header_scrolls_and_can_be_closed_and_reopened_in_place(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.simulate_window_resize(handle, gpui_kit::size(px(1120.), px(520.)));
    cx.update_window(handle, |_, window, cx| {
        open_sample(window, cx);
        let header = "proofread-file-collapse/crates/proofread/src/lib.rs";
        let first = "//! Proofread's application composition boundary.";
        assert!(visible_label(window, first));
        let at = window.find(header).bounds().center() - window.find("diff-body").bounds().origin;
        window.scroll(
            header,
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-120.))),
            cx,
        );
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            !visible_label(window, first),
            "wheel moves the code under the header"
        );
        window.click_at("diff-body", at, cx);
        window.render_frame(cx);
        assert!(visible_label(window, "Expand crates/proofread/src/lib.rs"));
        window.click_at("diff-body", at, cx);
        window.render_frame(cx);
        assert!(visible_label(window, first));
    })
    .expect("toggle the pinned header");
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
        let caption_bounds = window.find("proofread-commit-header").bounds();
        let subject = window
            .find("proofread-commit-subject")
            .label()
            .map(str::to_owned);
        assert!(visible_label(window, FIRST_FILE_LINE));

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
            window.find("proofread-commit-header").bounds(),
            caption_bounds,
            "the comparison caption stays put"
        );
        assert_eq!(
            window.find(row.clone()).selected(),
            Some(true),
            "selection is not lost while scrolling"
        );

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

#[gpui_kit::test]
fn a_file_without_a_text_diff_is_named_instead_of_showing_no_changes(cx: &mut TestAppContext) {
    /// The commit that changes a text file, then the record; the next one
    /// changes the record alone.
    const MIXED: usize = 5;
    let record = proofread_sample::REVIEW_RECORD_PATH;
    let open_commit = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, index| {
        window.click(format!("proofread-commit-row/{}", commit_id(index)), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    };
    let handle = open_proofread(cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        open_sample(window, cx);
        open_commit(window, cx, MIXED);

        assert!(window.find("proofread-file-indicator").visible());
        assert!(
            window.try_find("proofread-unsupported-artifacts").is_none(),
            "no band above the diff repeats what the file's header says"
        );
        support::next_file(window, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let summary = window
            .find(format!("proofread-no-text-diff/{record}"))
            .label()
            .expect("the artifact is named")
            .to_string();
        for expected in [
            "binary file",
            "no text diff",
            proofread_sample::REVIEW_RECORD_MEDIA,
            proofread_sample::REVIEW_RECORD_SCHEMA,
            "bytes",
        ] {
            assert!(
                summary.contains(expected),
                "the file's header says `{expected}`: {summary}"
            );
        }

        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 2")
        );
        assert_eq!(
            support::change_indicator(window),
            None,
            "there is no changed line to count"
        );

        open_commit(window, cx, MIXED + 1);
        assert!(
            window
                .find(format!("proofread-no-text-diff/{record}"))
                .visible()
        );
        assert_eq!(
            support::change_indicator(window),
            None,
            "there is no changed line to count"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_commits_message_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| open_sample(window, cx))
        .expect("open the sample");
    let body = cx
        .update_window(handle, |_, window, _| {
            window
                .find("proofread-commit-message")
                .label()
                .map(str::to_owned)
        })
        .expect("read the message");
    assert!(body.as_ref().is_some_and(|body| !body.is_empty()));
    assert_eq!(
        support::copy_by_dragging_over(cx, handle, "proofread-commit-message"),
        body
    );
}
