use crate::support;

use proofread_github_standin::{GitHub, PrFile, PullRequest};

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    Action as _, AnyWindowHandle, AppContext as _, Entity, MouseButton, Role, TestAppContext,
    VisualTestContext, Window,
};
use proofread::{ExtensionSources, Proofread, StateStore};
use proofread_coverage::CoverageMode;
use proofread_preferences::COVERAGE;
use tempfile::TempDir;

macro_rules! in_both_scrolls {
    ($scenario:ident) => {
        mod $scenario {
            use super::*;

            #[gpui_kit::test]
            fn one_file_at_a_time(cx: &mut TestAppContext) {
                $scenario(cx, Scroll::Single);
            }

            #[gpui_kit::test]
            fn in_one_scroll(cx: &mut TestAppContext) {
                $scenario(cx, Scroll::Continuous);
            }
        }
    };
}

const LIB_BEFORE: &str = "fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\nfn five() {}\n";
const LIB_AFTER: &str =
    "fn one() {}\nfn two() {}\nfn three() -> u8 { 3 }\nfn four() {}\nfn five() {}\nfn six() {}\n";

/// ```text
/// root --- main
///      \-- topic (edits src/lib.rs, renames a file, changes a binary file)
/// ```
struct Fixture {
    dir: TempDir,
}

fn entry(path: &str, id: git2::Oid) -> git2::IndexEntry {
    git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100_644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

fn tree<'repo>(repository: &'repo git2::Repository, files: &[(&str, &[u8])]) -> git2::Tree<'repo> {
    let mut index = git2::Index::new().expect("an in-memory index");
    for (path, bytes) in files {
        let id = repository.blob(bytes).expect("a blob");
        index.add(&entry(path, id)).expect("an entry");
    }
    let id = index.write_tree_to(repository).expect("a tree");
    repository.find_tree(id).expect("the tree")
}

fn fixture() -> Fixture {
    let dir = TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let root_tree = tree(
        &repository,
        &[
            ("src/lib.rs", LIB_BEFORE.as_bytes()),
            ("moved-from.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 255]),
        ],
    );
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Open the workspace",
            &root_tree,
            &[],
        )
        .expect("the root commit");
    let root_commit = repository.find_commit(root).expect("the root");
    let topic_tree = tree(
        &repository,
        &[
            ("src/lib.rs", LIB_AFTER.as_bytes()),
            ("docs/moved.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
        ],
    );
    repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            "Propose changes",
            &topic_tree,
            &[&root_commit],
        )
        .expect("the topic commit");
    let extra_tree = tree(
        &repository,
        &[
            ("src/lib.rs", b"fn one() {}\nfn extra() {}\n"),
            ("moved-from.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 255]),
        ],
    );
    repository
        .commit(
            Some("refs/heads/extra"),
            &signature,
            &signature,
            "Propose something else",
            &extra_tree,
            &[&root_commit],
        )
        .expect("the extra commit");
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root_commit);
    drop(root_tree);
    drop(topic_tree);
    drop(extra_tree);
    Fixture { dir }
}

impl Fixture {
    fn path(&self) -> &Path {
        self.dir.path()
    }
}

struct Data {
    dir: TempDir,
}

impl Data {
    fn new() -> Self {
        Self {
            dir: TempDir::new().expect("a temporary state directory"),
        }
    }

    fn preferring(mode: &str) -> Self {
        let data = Self::new();
        data.prefer(mode);
        data
    }

    fn prefer(&self, mode: &str) {
        support::prefer(self.dir.path(), mode);
    }

    fn open(&self, cx: &mut TestAppContext) -> AnyWindowHandle {
        self.open_with(self.sources(), cx)
    }

    fn open_with(&self, sources: ExtensionSources, cx: &mut TestAppContext) -> AnyWindowHandle {
        self.open_view(sources, cx).0
    }

    fn open_view(
        &self,
        sources: ExtensionSources,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Proofread>) {
        cx.update(proofread::init);
        let root = self.dir.path();
        let store = StateStore::at(root.join("state").join("workspace.json"));
        support::open_app(cx, support::Entry::State(sources, Some(store)))
    }

    fn sources(&self) -> ExtensionSources {
        let root = self.dir.path();
        ExtensionSources::at(root.join("plugins"), root.join("data"))
    }

    fn saved_preferences(&self) -> PathBuf {
        self.dir.path().join("state/config/preferences.json")
    }

    fn coverage_files(&self) -> Vec<PathBuf> {
        let directory = self.dir.path().join("state").join("coverage");
        std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .map(|entry| entry.expect("an entry").path())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn drafts(&self) -> Vec<PathBuf> {
        let directory = self.dir.path().join("state").join("drafts");
        std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .map(|entry| entry.expect("an entry").path())
                    .collect()
            })
            .unwrap_or_default()
    }
}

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
    let seen = cx
        .update_window(handle, |_, window, _| {
            let mut labels = visible_labels(window);
            labels.extend(label_of(window, "proofread-plugin-error-message"));
            labels
        })
        .unwrap_or_default();
    panic!("the workspace did not reach the expected state within 30 s; it shows {seen:#?}");
}

fn label_of(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn sees(window: &Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

fn sees_part(window: &Window, part: &str) -> bool {
    visible_labels(window)
        .iter()
        .any(|label| label.contains(part))
}

fn visible_labels(window: &Window) -> Vec<String> {
    let mut labels = Vec::new();
    for role in [
        Role::Group,
        Role::ListItem,
        Role::Button,
        Role::Status,
        Role::Label,
    ] {
        for element in window.find_all_by_role(role) {
            if element.visible()
                && let Some(label) = support::name(&element)
            {
                labels.push(label.to_owned());
            }
        }
    }
    labels
}

fn click_element(window: &mut Window, element: &ElementSnapshot, cx: &mut gpui_kit::App) {
    let center = element.bounds().center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

fn review_topic(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    open_repository(cx, handle, fixture);
    compare(cx, handle, "main", "topic");
}

fn open_repository(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window, _| support::can_compare(window));
}

fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    settle_until(cx, handle, |window, _| {
        window
            .try_find(format!("proofread-branch-target/refs/heads/{target}"))
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-branch-target/refs/heads/{target}"), cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    settle_until(cx, handle, |window, _| {
        window
            .try_find(format!("proofread-branch-feature/refs/heads/{feature}"))
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-branch-feature/refs/heads/{feature}"), cx);
    })
    .expect("choose the feature");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
            && window.try_find("proofread-branch-title").is_some()
    });
}

fn open_file(cx: &mut TestAppContext, handle: AnyWindowHandle, row: &str) {
    cx.update_window(handle, |_, window, cx| {
        let element = window
            .find_all_by_label(row)
            .into_iter()
            // The list's row, which has a selected state; a file's header in the
            // scroll can carry the same words.
            .find(|element| element.visible() && element.selected().is_some())
            .unwrap_or_else(|| panic!("a visible row named {row}"));
        click_element(window, &element, cx);
    })
    .expect("select the file");
    settle_until(cx, handle, |window, _| {
        window
            .find_all_by_label(row)
            .iter()
            .any(|element| element.selected() == Some(true))
    });
}

const BINARY: &str = "Modified, binary file, no text diff: assets/logo.bin";
const RENAMED: &str = "Renamed from moved-from.txt, no content change: docs/moved.txt";
const LIB: &str = "Modified: src/lib.rs";

fn reviewed(row: &str) -> String {
    format!("{row}, reviewed")
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn selected_row(window: &Window) -> Option<String> {
    window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .find(|row| row.selected() == Some(true))
        .and_then(|row| row.label().map(str::to_owned))
}

#[gpui_kit::test]
fn a_reviewer_marks_a_file_reviewed_and_moves_on_with_one_key(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, BINARY);

    press(cx, handle, "r");

    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, &reviewed(BINARY)),
            "the row says it is reviewed"
        );
        assert_eq!(
            selected_row(window).as_deref(),
            Some(RENAMED),
            "the next file is on show"
        );
        assert_eq!(total(window).as_deref(), Some("1 of 3 reviewed · 1 by you"));
    })
    .expect("observe");
}

/// Scroll the diff by the wheel: positive reads on, negative goes back.
fn wheel(cx: &mut TestAppContext, handle: AnyWindowHandle, pixels: f32) {
    cx.update_window(handle, |_, window, cx| {
        window.scroll(
            "diff-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-pixels))),
            cx,
        );
    })
    .expect("scroll the diff");
    settle_frames(cx, handle);
}

fn scroll_top(window: &Window) -> gpui_kit::Pixels {
    window.find("diff-body").bounds().top()
}

fn header_top(window: &Window, path: &str) -> Option<gpui_kit::Pixels> {
    window
        .try_find(format!("proofread-file-path/{path}"))
        .map(|name| name.bounds().top())
}

#[gpui_kit::test]
fn marking_a_file_collapses_it_in_the_scroll_and_brings_the_next_unreviewed_file_to_the_top(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LIB);
    cx.update_window(handle, |_, window, _| {
        assert!(is_open(window, "src/lib.rs"), "a file to read is open");
    })
    .expect("open before it is marked");
    // The list's order is the diff's: assets first, then the rename, then lib.
    open_file(cx, handle, BINARY);

    press(cx, handle, "r");
    settle_frames(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert!(is_open(window, "src/lib.rs"), "the others are still open");
        let top = header_top(window, "docs/moved.txt").expect("the next file's header");
        assert!(
            (top - scroll_top(window)).abs() < gpui_kit::px(16.),
            "the next file that is not reviewed is at the top: {top:?} in {:?}",
            window.find("diff-body").bounds()
        );
    })
    .expect("moved on");
    wheel(cx, handle, -40.);
    cx.update_window(handle, |_, window, _| {
        assert!(
            is_collapsed(window, "assets/logo.bin"),
            "the marked file is its header alone"
        );
    })
    .expect("collapsed");
}

fn total(window: &Window) -> Option<String> {
    label_of(window, "proofread-files-coverage")
}

fn file_state(window: &Window, path: &str) -> Option<String> {
    window
        .try_find(format!("proofread-file-mark/{path}"))
        .and_then(|element| element.label().map(str::to_owned))
}

fn is_collapsed(window: &Window, path: &str) -> bool {
    sees(window, &format!("Expand {path}"))
}

fn is_open(window: &Window, path: &str) -> bool {
    sees(window, &format!("Collapse {path}"))
}

fn mark_row(cx: &mut TestAppContext, handle: AnyWindowHandle, row: &str) {
    open_file(cx, handle, row);
    press(cx, handle, "r");
}

fn open_comparison(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| support::open_comparison(window, cx))
        .expect("open Comparison…");
}

fn click_id(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| window.click(id.to_owned(), cx))
        .expect("click");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn click_at(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    at: gpui_kit::Point<gpui_kit::Pixels>,
) {
    cx.update_window(handle, |_, window, cx| {
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .expect("click");
    settle_frames(cx, handle);
}

#[gpui_kit::test]
fn a_click_beside_a_small_control_still_reaches_it(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    let inside = gpui_kit::px(2.);

    // The corner of the box's lane in the file list, well off the box itself.
    let (before, corner) = cx
        .update_window(handle, |_, window, _| {
            let row = window
                .find_all_by_label(LIB)
                .into_iter()
                .find(|element| element.visible() && element.selected().is_some())
                .expect("the file's row")
                .bounds();
            let lane = window
                .find_all_by_label("Mark src/lib.rs reviewed")
                .into_iter()
                .find(|element| element.visible())
                .expect("the row's box")
                .bounds();
            assert!(
                lane.size.height >= row.size.height - gpui_kit::px(3.),
                "the lane is as high as the row: {lane:?} in {row:?}"
            );
            (
                selected_row(window),
                gpui_kit::point(lane.left() + inside, lane.top() + inside),
            )
        })
        .expect("measure the lane");
    click_at(cx, handle, corner);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)), "the mark was set");
        assert_eq!(selected_row(window), before, "and the file was not opened");
    })
    .expect("marked from the lane's corner");

    // The heading's collapse arrow, from the heading's own corner.
    let target = |window: &Window| window.find("proofread-file-collapse/src/lib.rs").bounds();
    for open in [true, false] {
        let corner = cx
            .update_window(handle, |_, window, _| {
                let target = target(window);
                // Past the grab area of the divider beside the diff.
                gpui_kit::point(target.left() + inside * 3., target.top() + inside)
            })
            .expect("measure the heading");
        click_at(cx, handle, corner);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(is_open(window, "src/lib.rs"), open);
            assert_eq!(is_collapsed(window, "src/lib.rs"), !open);
        })
        .expect("toggled once by one click");
    }

    // The path, counts and the space to their right all toggle the same file.
    for (part, open) in [
        ("path", true),
        ("counts", false),
        ("collapse", true),
        ("path", false),
    ] {
        click_id(cx, handle, &format!("proofread-file-{part}/src/lib.rs"));
        cx.update_window(handle, |_, window, _| {
            assert_eq!(is_open(window, "src/lib.rs"), open, "clicked {part}");
            assert!(sees(window, &reviewed(LIB)), "the mark did not change");
        })
        .expect("toggled the file without changing its mark");
    }

    // The heading's Reviewed, above its words.
    let edge = cx
        .update_window(handle, |_, window, _| {
            let control = window.find("proofread-file-reviewed/src/lib.rs").bounds();
            let heading = target(window);
            assert!(
                control.size.height >= heading.size.height * 0.75,
                "as high as the heading's row: {control:?} in {heading:?}"
            );
            gpui_kit::point(control.center().x, control.top() + inside)
        })
        .expect("measure the control");
    click_at(cx, handle, edge);
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &reviewed(LIB)), "the mark was removed");
    })
    .expect("unmarked from the control's edge");
}

#[gpui_kit::test]
fn a_reviewed_file_is_unmarked_without_moving_and_marking_twice_adds_nothing(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, LIB);
    open_file(cx, handle, &reviewed(LIB));
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("1 of 3 reviewed · 1 by you"));
        assert!(is_collapsed(window, "src/lib.rs"));
    })
    .expect("marking twice");

    open_file(cx, handle, &reviewed(LIB));
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
        assert_eq!(
            selected_row(window).as_deref(),
            Some(LIB),
            "unmarking does not move"
        );
        assert!(!sees(window, &reviewed(LIB)));
        assert!(
            is_open(window, "src/lib.rs"),
            "an unreviewed file is open to read again"
        );
    })
    .expect("unmarked");
}

#[gpui_kit::test]
fn the_pointer_marks_with_the_reviewed_control_of_a_header_and_a_collapsed_header_opens_without_unmarking(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    cx.update_window(handle, |_, window, _| {
        let control = window.find("proofread-file-reviewed/src/lib.rs");
        assert_eq!(control.label(), Some("Reviewed"));
        assert_eq!(control.checked(), Some(false));
    })
    .expect("each header has the control");
    click_id(cx, handle, "proofread-file-reviewed/src/lib.rs");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)), "marked by pointer");
        assert!(is_collapsed(window, "src/lib.rs"));
        assert_eq!(
            window.find("proofread-file-reviewed/src/lib.rs").checked(),
            Some(true)
        );
        assert_eq!(
            window
                .find("proofread-file-mark/src/lib.rs")
                .label()
                .map(|l| l.starts_with("Reviewed by you")),
            Some(true),
            "the collapsed header says who marked it"
        );
        assert_eq!(
            window.find("proofread-file-path/src/lib.rs").label(),
            Some("src/lib.rs"),
            "and still has its path"
        );
        assert!(
            window
                .try_find("proofread-file-counts/src/lib.rs")
                .is_some(),
            "and its counts"
        );
    })
    .expect("collapsed with its mark");

    cx.update_window(handle, |_, window, cx| {
        let chevron = window
            .find_all_by_label("Expand src/lib.rs")
            .into_iter()
            .find(|element| element.visible())
            .expect("the header's own control");
        click_element(window, &chevron, cx);
    })
    .expect("open it");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(is_open(window, "src/lib.rs"), "opened by hand");
        assert!(sees(window, &reviewed(LIB)), "the mark stays");
        assert_eq!(total(window).as_deref(), Some("1 of 3 reviewed · 1 by you"));
    })
    .expect("opened without unmarking");

    click_id(cx, handle, "proofread-file-reviewed/src/lib.rs");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &reviewed(LIB)));
        assert!(is_open(window, "src/lib.rs"));
        assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
    })
    .expect("unmarked by pointer");
}

#[gpui_kit::test]
fn the_key_works_from_the_diff_and_the_commands_are_named_where_a_reviewer_looks(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LIB);
    press(cx, handle, "enter");
    cx.update_window(handle, |_, window, _| {
        let control = window.find("proofread-file-reviewed/src/lib.rs");
        assert_eq!(control.label(), Some("Reviewed"));
    })
    .expect("the command is named in the header");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)));
        assert_eq!(selected_row(window).as_deref(), Some(&*reviewed(LIB)));
        let notice = label_of(window, "proofread-coverage-notice").unwrap_or_default();
        assert!(
            notice.contains("2 earlier files are still unreviewed"),
            "{notice}"
        );
        assert!(
            is_collapsed(window, "src/lib.rs"),
            "the last file collapses too, and the notice is at its header"
        );
    })
    .expect("the end of the list is stated");
    click_id(cx, handle, "proofread-first-unreviewed");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(BINARY));
        assert!(window.try_find("proofread-coverage-notice").is_none());
        assert!(window.try_find("proofread-first-unreviewed").is_none());
        assert_eq!(total(window).as_deref(), Some("1 of 3 reviewed · 1 by you"));
    })
    .expect("the shortcut goes to the first unreviewed file without moving the old notice");
}

#[gpui_kit::test]
fn the_files_heading_names_the_definition_around_the_current_change(cx: &mut TestAppContext) {
    let before = "struct Store;\n\nimpl Store {\n    fn load(&self) -> u8 {\n        1\n    }\n}\n";
    let after = before.replace("        1\n", "        2\n");
    let fixture = fixture();
    commit_on(
        &fixture,
        "before",
        &["main"],
        &main_files(before),
        "Add a store",
    );
    commit_on(
        &fixture,
        "after",
        &["before"],
        &main_files(&after),
        "Load two",
    );
    let data = Data::new();
    let handle = data.open(cx);
    open_repository(cx, handle, &fixture);
    compare(cx, handle, "before", "after");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-scope/src/lib.rs").as_deref(),
            Some("The change is in fn load")
        );
    })
    .expect("the heading names the function");
}

#[gpui_kit::test]
fn a_collapsed_last_file_still_has_the_room_that_lets_it_reach_the_top(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, LIB);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(is_collapsed(window, "src/lib.rs"));
        assert!(
            sees(window, "End of the review"),
            "the room under the last file is still there, and says what it is"
        );
        let header = header_top(window, "src/lib.rs").expect("the last file's header");
        assert!(
            (header - scroll_top(window)).abs() < gpui_kit::px(16.),
            "the last file is at the top of the scroll: {header:?} in {:?}",
            window.find("diff-body").bounds()
        );
    })
    .expect("a collapsed last file at the top");
    cx.update_window(handle, |_, window, cx| {
        let chevron = window
            .find_all_by_label("Expand src/lib.rs")
            .into_iter()
            .find(|element| element.visible())
            .expect("the header's own control");
        click_element(window, &chevron, cx);
    })
    .expect("open it");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(is_open(window, "src/lib.rs"));
        assert!(sees(window, "End of the diff of src/lib.rs"));
        assert!(sees(window, "End of the review"));
    })
    .expect("open again");
}

#[gpui_kit::test]
fn scrolling_to_a_finding_in_a_reviewed_file_opens_the_file_and_leaves_the_mark(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LIB);
    press(cx, handle, "enter");
    cx.update_window(handle, |_, window, cx| {
        window.press("c", cx);
    })
    .expect("open the composer");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("A line of the library", cx);
        window.press("secondary-enter", cx);
    })
    .expect("save the finding");
    settle_frames(cx, handle);
    open_file(cx, handle, "Modified: src/lib.rs, 1 finding");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(is_collapsed(window, "src/lib.rs"), "marked, so collapsed");
    })
    .expect("collapsed");

    support::open_list_tab_in(cx, handle, 1);
    click_id(cx, handle, "proofread-finding-row/finding-1");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, "End of the diff of src/lib.rs") && !is_collapsed(window, "src/lib.rs"),
            "the file opened, its lines on screen"
        );
        assert!(
            sees_part(window, "A line of the library"),
            "and the finding is on screen"
        );
    })
    .expect("opened");
    support::open_list_tab_in(cx, handle, 0);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 3 reviewed · 1 by you"),
            "the mark stays"
        );
        assert!(
            sees(window, "Modified: src/lib.rs, 1 finding, reviewed"),
            "{:#?}",
            rows(window)
        );
    })
    .expect("opened, still reviewed");
}

#[gpui_kit::test]
fn a_composer_opened_in_a_reviewed_file_opens_the_file_and_leaves_the_mark(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LIB);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(is_collapsed(window, "src/lib.rs"), "marked, so collapsed");
    })
    .expect("collapsed");

    press(cx, handle, "c");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_some() && !is_collapsed(window, "src/lib.rs"),
            "the file opened for the composer under its line"
        );
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 3 reviewed · 1 by you"),
            "the mark stays"
        );
    })
    .expect("opened, still reviewed");
}

#[gpui_kit::test]
fn the_next_file_skips_those_already_reviewed(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, RENAMED);
    open_file(cx, handle, BINARY);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected_row(window).as_deref(),
            Some(LIB),
            "the reviewed rename is skipped"
        );
    })
    .expect("skips");
}

#[gpui_kit::test]
fn who_marked_a_file_and_when_can_be_read_without_a_pointer(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, BINARY);
    open_file(cx, handle, &reviewed(BINARY));
    cx.update_window(handle, |_, window, _| {
        let state =
            file_state(window, "assets/logo.bin").expect("the file's header says its state");
        assert!(
            state.starts_with("Reviewed by you, manually · 20") && state.ends_with(" UTC"),
            "{state}"
        );
        assert_eq!(
            window
                .find("proofread-file-mark/assets/logo.bin")
                .label()
                .map(|label| label.starts_with("Reviewed by you")),
            Some(true)
        );
        let labels = visible_labels(window);
        assert!(
            labels
                .iter()
                .any(|label| label.starts_with("Reviewed by you, manually · ")),
            "the row's lane says who: {labels:#?}"
        );
        assert_eq!(
            labels
                .iter()
                .filter(|label| *label == "Not reviewed")
                .count(),
            2
        );
        for label in visible_labels(window) {
            let lower = label.to_lowercase();
            assert!(
                !lower.contains("approved") && !lower.contains("accepted"),
                "{label}"
            );
        }
    })
    .expect("attribution");
}

fn write_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.update_window(handle, |_, window, cx| window.press("shift-c", cx))
        .expect("open the editor");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input(words, cx);
        window.press("secondary-enter", cx);
    })
    .expect("save");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

#[gpui_kit::test]
fn the_files_footer_totals_the_reviewed_files_with_who_marked_them(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("0 of 3 reviewed")
        );
        assert!(
            window.try_find("proofread-coverage-strip").is_none(),
            "the diff starts under the header: no strip with a second total"
        );
    })
    .expect("nothing reviewed yet");
    mark_row(cx, handle, BINARY);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 3 reviewed · 1 by you")
        );
        assert!(
            sees_part(window, "Reviewed by you, manually"),
            "the marked file's row carries its mark, with its source"
        );
    })
    .expect("the footer after a mark");
}

#[gpui_kit::test]
fn reading_stepping_and_writing_findings_never_mark_a_file(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LIB);
    for key in [
        "enter", "n", "n", "p", "end", "pagedown", "escape", "down", "up", "]", "[",
    ] {
        press(cx, handle, key);
    }
    write_finding(cx, handle, "A question about this file.");
    support::open_list_tab_in(cx, handle, 1);
    support::open_list_tab_in(cx, handle, 0);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
        assert!(sees_part(window, "A question about this file."));
        assert!(
            !visible_labels(window)
                .iter()
                .any(|label| label.ends_with(", reviewed"))
        );
    })
    .expect("nothing was marked");
    assert!(
        !data.dir.path().join("state").join("coverage").exists(),
        "no coverage was written for a review nobody marked"
    );
}

#[gpui_kit::test]
fn off_shows_no_mark_total_control_or_collapse_offers_no_keys_and_erases_nothing(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, BINARY);
    mark_row(cx, handle, LIB);
    open_file(cx, handle, RENAMED);
    write_finding(cx, handle, "Keep me.");
    let first_state = {
        open_file(cx, handle, &reviewed(BINARY));
        cx.update_window(handle, |_, window, _| file_state(window, "assets/logo.bin"))
            .expect("state")
    };
    cx.update_window(handle, |_, window, _| {
        assert!(is_collapsed(window, "src/lib.rs"), "reviewed, so collapsed");
    })
    .expect("collapsed while Manual");

    data.prefer("off");
    let (mut off, reopened) = reopen_topic(cx, &data);
    off.update_window(reopened, |_, window, _| {
        assert!(total(window).is_none(), "no total");
        assert!(
            window
                .try_find("proofread-file-reviewed/src/lib.rs")
                .is_none()
                && window.try_find("proofread-file-mark/src/lib.rs").is_none(),
            "no Reviewed control or mark in a header"
        );
        assert!(!sees(window, &reviewed(BINARY)), "no row marks");
        assert!(!sees_part(window, "Not reviewed"));
        assert!(
            is_open(window, "src/lib.rs") && is_open(window, "docs/moved.txt"),
            "nothing is collapsed"
        );
        assert!(window.try_find("proofread-coverage-strip").is_none());
    })
    .expect("off hides coverage");

    off.update_window(reopened, |_, window, cx| {
        for key in ["mark-reviewed", "unreview"] {
            let label = support::command_label(window, cx, "reviewed", key);
            assert!(
                label
                    .as_deref()
                    .is_none_or(|label| label.contains("Coverage is off")),
                "{key} is not offered: {label:?}"
            );
        }
    })
    .expect("the commands say why");
    open_file(&mut off, reopened, LIB);
    let before = off
        .update_window(reopened, |_, window, _| selected_row(window))
        .expect("row");
    press(&mut off, reopened, "r");
    press(&mut off, reopened, "u");
    press(&mut off, reopened, "enter");
    press(&mut off, reopened, "r");
    off.update_window(reopened, |_, window, _| {
        assert_eq!(selected_row(window), before, "r does not move on while off");
        assert!(is_open(window, "src/lib.rs"));
    })
    .expect("r does nothing");
    assert_eq!(data.drafts().len(), 1, "the finding is still on disk");
    assert_eq!(data.coverage_files().len(), 1, "and so is the mark");
    let marks = coverage_text(&data);

    data.prefer("manual");
    let (mut manual, again) = reopen_topic(&mut off, &data);
    manual
        .update_window(again, |_, window, _| {
            assert_eq!(total(window).as_deref(), Some("2 of 3 reviewed · 2 by you"));
            assert!(sees(window, &reviewed(BINARY)), "the earlier mark is back");
            assert!(is_collapsed(window, "src/lib.rs"), "and it is collapsed");
        })
        .expect("manual again");
    wheel(&mut manual, again, -400.);
    manual
        .update_window(again, |_, window, _| {
            assert!(
                sees_part(window, "1 finding"),
                "the finding was never touched"
            );
            assert_eq!(
                file_state(window, "assets/logo.bin"),
                first_state,
                "who and when are as they were"
            );
        })
        .expect("the earlier marks, as they were");
    assert_eq!(coverage_text(&data), marks, "nothing was rewritten");
}

#[gpui_kit::test]
fn marks_are_there_after_a_restart_collapsed_and_the_mode_is_the_documents(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, BINARY);
    mark_row(cx, handle, LIB);
    assert_eq!(data.coverage_files().len(), 1);

    let (mut restarted, reopened) = reopen_topic(cx, &data);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees(window, &reviewed(BINARY)));
            assert!(sees(window, &reviewed(LIB)));
            assert_eq!(total(window).as_deref(), Some("2 of 3 reviewed · 2 by you"));
            assert!(
                is_collapsed(window, "src/lib.rs"),
                "what was reviewed is collapsed again, where the reviewer was"
            );
        })
        .expect("the marks are restored");
    wheel(&mut restarted, reopened, -400.);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(is_collapsed(window, "assets/logo.bin"));
            assert!(is_open(window, "docs/moved.txt"), "and what is not is open");
        })
        .expect("the marks are restored");
    data.prefer("off");
    let mut third = restarted.new_app();
    let again = data.open(&mut third);
    settle_until(&mut third, again, |window, _| support::can_compare(window));
    compare(&mut third, again, "main", "extra");
    third
        .update_window(again, |_, window, _| {
            assert!(total(window).is_none(), "Off applies to another review too");
        })
        .expect("mode follows the document");
    data.prefer("manual");
    let mut fourth = third.new_app();
    let last = data.open(&mut fourth);
    settle_until(&mut fourth, last, |window, _| support::can_compare(window));
    compare(&mut fourth, last, "main", "extra");
    fourth
        .update_window(last, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("0 of 1 reviewed"),
                "a different review has its own marks"
            );
        })
        .expect("distinct reviews");
}

#[gpui_kit::test]
fn manual_is_the_default_when_nothing_was_chosen_and_the_review_has_no_mode_control(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
        assert!(
            window
                .try_find("proofread-file-reviewed/src/lib.rs")
                .is_some(),
            "marks are collected by hand"
        );
        for id in [
            "proofread-coverage-manual",
            "proofread-coverage-automatic",
            "proofread-coverage-off",
            "proofread-coverage-strip",
        ] {
            assert!(
                window.try_find(id).is_none(),
                "{id} is gone from the review"
            );
        }
    })
    .expect("manual");
    press(cx, handle, "end");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
    })
    .expect("nothing is marked by reading");
}

#[gpui_kit::test]
fn r_and_u_are_letters_in_a_text_field_and_keys_everywhere_else(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LIB);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-file-name-filter", cx);
        window.input("ruru", cx);
        window.render_frame(cx);
    })
    .expect("type in the name filter");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            total(window).as_deref(),
            Some("0 of 3 reviewed"),
            "nothing was marked by typing"
        );
        assert!(is_open(window, "src/lib.rs"));
        let field = window.find("proofread-file-name-filter");
        assert!(
            field.value().is_some_and(|text| text == "ruru"),
            "the letters went into the field: {:?}",
            field.value()
        );
    })
    .expect("letters in the field");
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..4 {
            window.press("backspace", cx);
        }
        window.render_frame(cx);
    })
    .expect("clear the filter");
    cx.run_until_parked();
    open_file(cx, handle, LIB);
    press(cx, handle, "enter");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)), "r marks from the diff");
        assert!(is_collapsed(window, "src/lib.rs"));
    })
    .expect("marked from the diff");
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &reviewed(LIB)), "u unmarks from the diff");
        assert!(is_open(window, "src/lib.rs"));
    })
    .expect("unmarked from the diff");
}

#[gpui_kit::test]
fn the_old_toggle_key_does_nothing_and_no_command_switches_coverage(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, LIB);
    for _ in 0..2 {
        press(cx, handle, "secondary-alt-m");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("1 of 3 reviewed · 1 by you"),
                "coverage is neither switched off nor changed"
            );
            assert!(sees(window, &reviewed(LIB)));
            assert!(
                window
                    .try_find("proofread-file-reviewed/src/lib.rs")
                    .is_some(),
                "the controls are still there"
            );
        })
        .expect("the key did nothing");
    }
    cx.update_window(handle, |_, window, cx| {
        assert!(
            support::command_label(window, cx, "switch coverage", "switch-coverage").is_none(),
            "the palette has no row that switches coverage"
        );
    })
    .expect("the registry has no such command");
}

fn advance_topic(fixture: &Fixture, message: &str, lib: &str) {
    let repository = git2::Repository::open(fixture.path()).expect("the repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_999, 60),
    )
    .expect("a signature");
    let parent = repository
        .find_reference("refs/heads/topic")
        .and_then(|reference| reference.peel_to_commit())
        .expect("the topic tip");
    let tree = tree(
        &repository,
        &[
            ("src/lib.rs", lib.as_bytes()),
            ("docs/moved.txt", b"same words\n"),
            ("assets/logo.bin", &[0, 1, 2, 3, 4, 255]),
        ],
    );
    repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            message,
            &tree,
            &[&parent],
        )
        .expect("a commit on topic");
}

fn reopen_topic(cx: &mut TestAppContext, data: &Data) -> (TestAppContext, AnyWindowHandle) {
    let mut restarted = cx.new_app();
    let handle = data.open(&mut restarted);
    settle_until(&mut restarted, handle, |window, _| {
        support::can_compare(window)
    });
    compare(&mut restarted, handle, "main", "topic");
    settle_frames(&mut restarted, handle);
    (restarted, handle)
}

#[gpui_kit::test]
fn a_new_commit_with_the_same_changes_keeps_every_mark(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    for row in [BINARY, RENAMED, LIB] {
        mark_row(cx, handle, row);
    }
    advance_topic(&fixture, "Reword only", LIB_AFTER);

    let (mut restarted, reopened) = reopen_topic(cx, &data);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(total(window).as_deref(), Some("3 of 3 reviewed · 3 by you"));
        })
        .expect("marks carried by identical changes");
}

#[gpui_kit::test]
fn a_mark_never_covers_a_change_that_differs_and_is_not_deleted(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    for row in [BINARY, RENAMED, LIB] {
        mark_row(cx, handle, row);
    }
    advance_topic(&fixture, "Rewrite the library", "fn rewritten() {}\n");

    let (mut restarted, reopened) = reopen_topic(cx, &data);
    let earlier =
        format!("{LIB}, needs another look: its final content changed since it was marked");
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("2 of 3 reviewed · 2 by you · 1 needs another look")
            );
            assert!(
                sees(window, &earlier),
                "the row says its mark is for an earlier change"
            );
            assert!(!sees(window, &reviewed(LIB)));
            assert!(
                sees(window, &reviewed(BINARY)),
                "unchanged files keep theirs"
            );
        })
        .expect("the changed file is not shown as reviewed");
    let stored = |data: &Data| {
        let files = data.coverage_files();
        assert_eq!(files.len(), 1);
        std::fs::read_to_string(&files[0]).expect("the coverage file")
    };
    assert_eq!(
        stored(&data).matches("\"by\"").count(),
        3,
        "the earlier mark is still stored"
    );
    open_file(&mut restarted, reopened, &earlier);
    press(&mut restarted, reopened, "r");
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(total(window).as_deref(), Some("3 of 3 reviewed · 3 by you"));
        })
        .expect("marked again");
    assert_eq!(
        stored(&data).matches("\"by\"").count(),
        3,
        "marking the new change replaces the mark of the earlier one"
    );
}

#[gpui_kit::test]
fn the_same_branch_names_in_two_repositories_have_separate_marks(cx: &mut TestAppContext) {
    let first = fixture();
    let second = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &first);
    mark_row(cx, handle, BINARY);

    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    open_repository(&mut restarted, reopened, &second);
    compare(&mut restarted, reopened, "main", "topic");
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
        })
        .expect("the other repository's review has no marks");
    assert_eq!(data.coverage_files().len(), 1);
}

#[gpui_kit::test]
fn a_mark_that_cannot_be_saved_says_so_and_is_not_shown_as_kept(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    std::fs::create_dir_all(data.dir.path().join("state")).expect("the state directory");
    std::fs::write(data.dir.path().join("state").join("coverage"), "in the way").expect("block");
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, BINARY);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        let notice = label_of(window, "proofread-coverage-notice").unwrap_or_default();
        assert!(notice.contains("could not be saved"), "{notice}");
        assert!(!sees(window, &reviewed(BINARY)));
        assert_eq!(total(window).as_deref(), Some("0 of 3 reviewed"));
        assert_eq!(
            selected_row(window).as_deref(),
            Some(BINARY),
            "the reviewer stays"
        );
    })
    .expect("honest about the failure");
}

#[gpui_kit::test]
fn the_coverage_commands_are_reachable_at_the_smallest_window_and_by_tab(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let viewport = window.viewport_size();
        let id = "proofread-file-reviewed/assets/logo.bin";
        let bounds = window.find(id).bounds();
        assert!(
            bounds.right() <= viewport.width && bounds.bottom() <= viewport.height,
            "{id} is inside the minimum window: {bounds:?}"
        );
        tab_to(window, cx, "proofread-file-reviewed/assets/logo.bin");
        window.press("space", cx);
    })
    .expect("reach the control with the keyboard");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = label_of(window, "proofread-coverage-notice").unwrap_or_default();
        assert!(
            notice.starts_with("Marked assets/logo.bin reviewed."),
            "{notice}"
        );
    })
    .expect("the keyboard marked it");
}

fn tab_to(window: &mut Window, cx: &mut gpui_kit::App, id: &str) {
    for _ in 0..60 {
        window.render_frame(cx);
        if window.try_find(id.to_owned()).and_then(|e| e.focused()) == Some(true) {
            return;
        }
        window.press("tab", cx);
    }
    panic!("{id} is not reachable with Tab");
}

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: None,
        base_ref: "main",
        base_sha: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
        head_ref: "pr-reader",
        head_sha: "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766",
        merge_base_sha: "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
        files: vec![PrFile {
            path: "src/lib.rs",
            previous: None,
            status: "modified",
            old: Some("fn one() {}\n"),
            new: Some("fn one() {}\nfn two_reader() {}\n"),
        }],
    }
}

fn open_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("the first frame");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("open the pull request");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
    });
}

fn pull_request_sources(data: &Data, api: &str) -> ExtensionSources {
    let root = data.dir.path();
    ExtensionSources::at(root.join("plugins"), root.join("data"))
        .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"))
        .with_forge_api_base("github", api.to_owned())
}

#[gpui_kit::test]
fn coverage_of_a_pull_request_is_private_and_comes_back_after_a_restart(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let data = Data::new();
    let handle = data.open_with(pull_request_sources(&data, &github.url()), cx);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1104.), gpui_kit::px(900.)),
    );
    open_pull_request(cx, handle);
    open_file(cx, handle, LIB);
    let opened = github.received().len();
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)));
        assert_eq!(total(window).as_deref(), Some("1 of 1 reviewed · 1 by you"));
    })
    .expect("marked");
    assert_eq!(
        github.received().len(),
        opened,
        "marking made no request to the forge"
    );
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.method == "GET")
    );

    let mut restarted = cx.new_app();
    let reopened = data.open_with(pull_request_sources(&data, &github.url()), &mut restarted);
    open_pull_request(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees(window, &reviewed(LIB)));
            assert_eq!(total(window).as_deref(), Some("1 of 1 reviewed · 1 by you"));
        })
        .expect("the pull request's marks");
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.method == "GET")
    );
}

fn numbered(lines: usize, every: usize, edited: bool) -> String {
    (1..=lines)
        .map(|n| {
            if edited && n % every == 0 {
                format!("edited line {n}\n")
            } else {
                format!("line {n}\n")
            }
        })
        .collect()
}

/// ```text
/// a-short.txt  one edited line            (end of its diff is on screen)
/// a2-short.txt another one
/// b-long.txt   400 lines, every 10th edited (end is far below the first screen)
/// c-mid.txt    a second long file
/// d.bin        binary                      (no text diff)
/// e-moved.txt  renamed, content unchanged  (no text diff)
/// f-short.txt  one edited line
/// ```
fn auto_fixture() -> Fixture {
    let dir = TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let before = numbered(400, 10, false);
    let after = numbered(400, 10, true);
    let root_tree = tree(
        &repository,
        &[
            ("a-short.txt", b"one\ntwo\nthree\n"),
            ("a2-short.txt", b"up\ndown\nleft\n"),
            ("b-long.txt", before.as_bytes()),
            ("c-mid.txt", before.as_bytes()),
            ("d.bin", &[0, 1, 2, 3, 255]),
            ("e-from.txt", b"same words\n"),
            ("f-short.txt", b"red\ngreen\nblue\n"),
        ],
    );
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Open the workspace",
            &root_tree,
            &[],
        )
        .expect("the root commit");
    let root_commit = repository.find_commit(root).expect("the root");
    let topic_tree = tree(
        &repository,
        &[
            ("a-short.txt", b"one\nTWO\nthree\n"),
            ("a2-short.txt", b"up\nDOWN\nleft\n"),
            ("b-long.txt", after.as_bytes()),
            ("c-mid.txt", after.as_bytes()),
            ("d.bin", &[0, 1, 2, 3, 4, 255]),
            ("e-moved.txt", b"same words\n"),
            ("f-short.txt", b"red\nGREEN\nblue\n"),
        ],
    );
    repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            "Propose changes",
            &topic_tree,
            &[&root_commit],
        )
        .expect("the topic commit");
    let extra_tree = tree(
        &repository,
        &[
            ("a-short.txt", b"one\ntwo\nthree\nfour\n"),
            ("a2-short.txt", b"up\ndown\nleft\n"),
            ("b-long.txt", before.as_bytes()),
            ("c-mid.txt", before.as_bytes()),
            ("d.bin", &[0, 1, 2, 3, 255]),
            ("e-from.txt", b"same words\n"),
            ("f-short.txt", b"red\ngreen\nblue\n"),
        ],
    );
    repository
        .commit(
            Some("refs/heads/extra"),
            &signature,
            &signature,
            "Propose something else",
            &extra_tree,
            &[&root_commit],
        )
        .expect("the extra commit");
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root_commit);
    drop(root_tree);
    drop(topic_tree);
    drop(extra_tree);
    Fixture { dir }
}

const SHORT_A: &str = "Modified: a-short.txt";
const SHORT_A2: &str = "Modified: a2-short.txt";
const LONG_B: &str = "Modified: b-long.txt";
const LONG_C: &str = "Modified: c-mid.txt";
const BIN_D: &str = "Modified, binary file, no text diff: d.bin";
const MOVED_E: &str = "Renamed from e-from.txt, no content change: e-moved.txt";
const SHORT_F: &str = "Modified: f-short.txt";

fn automatically(row: &str) -> String {
    format!("{row}, reviewed automatically")
}

fn review_automatically(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    review_topic(cx, handle, fixture);
    read_as(cx, handle, Scroll::Single);
    settle_frames(cx, handle);
}

fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
    }
}

fn rows(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter_map(|row| row.label().map(str::to_owned))
        .collect()
}

fn a_short_file_is_marked_automatically_when_the_reviewer_moves_on_without_scrolling(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A));
        assert_eq!(total(window).as_deref(), Some("0 of 7 reviewed"));
    })
    .expect("opened in Automatic");

    press(cx, handle, "down");

    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A2));
        assert!(
            sees(window, &automatically(SHORT_A)),
            "the row says it was reviewed automatically: {:#?}",
            rows(window)
        );
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 reviewed · 1 automatically")
        );
    })
    .expect("marked");
}
in_both_scrolls!(a_short_file_is_marked_automatically_when_the_reviewer_moves_on_without_scrolling);

fn read_to_the_end(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "escape");
    press(cx, handle, "enter");
    press(cx, handle, "end");
    settle_frames(cx, handle);
}

/// Read the file on show to its end, so that its end has been on screen but it
/// has not scrolled out of the top: by the keys in a single file's diff, and by
/// the wheel in the one scroll.
fn read_file_to_its_end(cx: &mut TestAppContext, handle: AnyWindowHandle, scroll: Scroll) {
    match scroll {
        Scroll::Single => read_to_the_end(cx, handle),
        Scroll::Continuous => {
            for _ in 0..60 {
                let seen = cx
                    .update_window(handle, |_, window, _| {
                        visible_labels(window)
                            .iter()
                            .any(|label| label.starts_with("End of the diff of "))
                    })
                    .expect("look for the end");
                if seen {
                    // A little further, so the whole of the end is in view.
                    wheel(cx, handle, 60.);
                    return;
                }
                wheel(cx, handle, 300.);
            }
            panic!("the end of the file never came on screen");
        }
    }
}

fn rule(window: &Window) -> Option<String> {
    label_of(window, "proofread-coverage-rule")
}

#[gpui_kit::test]
fn a_long_file_left_before_its_end_is_not_marked_and_one_read_to_the_end_is(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    // Moving off the first short file, whose end is on screen, marks it; that
    // is the one mark every total below starts from.
    open_file(cx, handle, LONG_B);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(rule(window).as_deref(), Some("End not shown yet"));
    })
    .expect("the end is not in view yet");
    press(cx, handle, "enter");
    press(cx, handle, "pagedown");
    press(cx, handle, "]");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(LONG_C));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 reviewed · 1 automatically")
        );
        assert!(!sees(window, &automatically(LONG_B)));
    })
    .expect("not marked");

    read_to_the_end(cx, handle);
    press(cx, handle, "home");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            rule(window).as_deref(),
            Some("End shown: marks on leaving"),
            "having seen the end, scrolling back up does not take it back"
        );
    })
    .expect("still shown");
    press(cx, handle, "]");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(BIN_D));
        assert!(sees(window, &automatically(LONG_C)), "{:#?}", rows(window));
        assert!(!sees(window, &automatically(LONG_B)));
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 7 reviewed · 2 automatically")
        );
    })
    .expect("marked on leaving");
}

fn scroll_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    step: f32,
    what: &str,
    mut done: impl FnMut(&Window) -> bool,
) {
    for _ in 0..80 {
        if cx
            .update_window(handle, |_, window, _| done(window))
            .expect("look")
        {
            return;
        }
        wheel(cx, handle, step);
    }
    panic!("scrolling on never reached: {what}");
}

#[gpui_kit::test]
fn in_one_scroll_a_file_is_marked_once_its_end_was_on_screen_and_its_last_line_has_scrolled_out_of_the_top(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, Scroll::Continuous);
    cx.update_window(handle, |_, window, _| {
        assert!(
            visible_labels(window).contains(&"End of the diff of a-short.txt".to_owned()),
            "the first short file's end is on screen from the start"
        );
        assert_eq!(
            total(window).as_deref(),
            Some("0 of 7 reviewed"),
            "an end on screen is not enough while its last line is below the top"
        );
        assert_eq!(rule(window).as_deref(), Some("End shown: marks on leaving"));
    })
    .expect("end seen, not marked");

    let mut before: Option<String> = None;
    scroll_until(
        cx,
        handle,
        20.,
        "the second short file at the top",
        |window| {
            let top = selected_row(window);
            if top.as_deref() == Some(SHORT_A2) {
                return true;
            }
            before = total(window);
            assert_eq!(
                before.as_deref(),
                Some("0 of 7 reviewed"),
                "nothing is marked while the first file is still at the top"
            );
            false
        },
    );
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 reviewed · 1 automatically"),
            "only the file that scrolled out is marked"
        );
    })
    .expect("marked once it scrolled out");
}

#[gpui_kit::test]
fn in_one_scroll_a_file_read_to_its_end_is_marked_once_the_next_is_at_the_top(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, Scroll::Continuous);
    open_file(cx, handle, LONG_B);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 7 reviewed · 2 automatically")
        );
        assert!(
            !sees(window, &automatically(LONG_B)),
            "the file at the top is not marked"
        );
    })
    .expect("the short files");

    scroll_until(cx, handle, 400., "the end of the long file", |window| {
        visible_labels(window).contains(&"End of the diff of b-long.txt".to_owned())
    });
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &automatically(LONG_B)), "{:#?}", rows(window));
    })
    .expect("its end is on screen but it has not left");
    wheel(cx, handle, -200.);
    scroll_until(cx, handle, 200., "the next file at the top", |window| {
        selected_row(window).as_deref() == Some(LONG_C)
    });
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(LONG_B)), "{:#?}", rows(window));
        assert!(!sees(window, &automatically(LONG_C)));
        assert_eq!(
            total(window).as_deref(),
            Some("3 of 7 reviewed · 3 automatically")
        );
    })
    .expect("marked as it scrolled out");
}

#[gpui_kit::test]
fn in_one_scroll_jumping_past_a_file_whose_end_was_never_on_screen_marks_nothing(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, Scroll::Continuous);
    open_file(cx, handle, LONG_B);
    settle_frames(cx, handle);
    open_file(cx, handle, SHORT_F);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_F));
        assert!(
            sees(window, LONG_B) && sees(window, LONG_C),
            "the files whose end never came on screen are not reviewed: {:#?}",
            rows(window)
        );
        assert!(!sees(window, &automatically(BIN_D)));
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 7 reviewed · 2 automatically"),
            "only the two short files that were on screen are marked"
        );
    })
    .expect("nothing was marked by the jump");
    assert!(
        !coverage_text(&data).contains("b-long.txt") && !coverage_text(&data).contains("c-mid.txt"),
        "nothing is kept for the files jumped over"
    );
}

#[gpui_kit::test]
fn manual_and_off_mark_nothing_by_scrolling_past_files(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    for mode in ["manual", "off"] {
        let data = Data::preferring(mode);
        let mut app = cx.new_app();
        let handle = data.open(&mut app);
        review_reading(&mut app, handle, &fixture, Scroll::Continuous);
        open_file(&mut app, handle, LONG_B);
        settle_frames(&mut app, handle);
        open_file(&mut app, handle, SHORT_F);
        settle_frames(&mut app, handle);
        app.update_window(handle, |_, window, _| {
            let expected = (mode == "manual").then_some("0 of 7 reviewed");
            assert_eq!(total(window).as_deref(), expected, "{mode}");
            assert!(!sees_part(window, "reviewed automatically"), "{mode}");
        })
        .expect("nothing marked by passing files");
        assert!(data.coverage_files().is_empty(), "{mode}");
    }
}

#[gpui_kit::test]
fn a_file_passed_over_before_a_frame_drew_it_is_not_marked(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    // The first short file is on screen with its end. Down twice with no frame
    // between: the second short file is selected for an instant and never drawn.
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..2 {
            window.dispatch_action(proofread_ui_reader::ShowNextFile.boxed_clone(), cx);
        }
    })
    .expect("pass over");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(LONG_B));
        assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
        assert!(!sees(window, &automatically(SHORT_A2)));
        assert!(sees(window, SHORT_A2), "it is still not reviewed");
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 reviewed · 1 automatically")
        );
    })
    .expect("only the drawn file counts");
}

fn files_without_a_displayed_diff_need_an_explicit_mark_which_stays_manual(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    for row in [BIN_D, MOVED_E] {
        open_file(cx, handle, row);
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                rule(window).as_deref(),
                Some("No diff end: mark it"),
                "{row}"
            );
        })
        .expect("told");
    }
    press(cx, handle, "up");
    press(cx, handle, "down");
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_F));
        assert!(
            total(window).as_deref().is_some_and(|total| {
                // Passing the two short files at the top marked them in the one
                // scroll, as their ends had been on screen.
                total.starts_with("0 of 7")
                    || total.starts_with("1 of 7")
                    || (scroll == Scroll::Continuous && total.starts_with("2 of 7"))
            }),
            "{:?}",
            total(window)
        );
        assert!(!sees(window, &automatically(BIN_D)));
        assert!(!sees(window, &automatically(MOVED_E)));
    })
    .expect("not marked by the rule");

    open_file(cx, handle, BIN_D);
    press(cx, handle, "r");
    open_file(cx, handle, &reviewed(BIN_D));
    cx.update_window(handle, |_, window, _| {
        assert!(
            file_state(window, "d.bin")
                .unwrap_or_default()
                .starts_with("Reviewed by you, manually"),
            "attributed to the reviewer: {:?}",
            file_state(window, "d.bin")
        );
    })
    .expect("explicit mark");
}
in_both_scrolls!(files_without_a_displayed_diff_need_an_explicit_mark_which_stays_manual);

fn coverage_text(data: &Data) -> String {
    data.coverage_files()
        .iter()
        .map(|file| std::fs::read_to_string(file).expect("a coverage file"))
        .collect()
}

struct Way {
    name: &'static str,
    leaves_the_review: bool,
    go: fn(&mut TestAppContext, AnyWindowHandle),
}

fn ways_off_a_file() -> Vec<Way> {
    vec![
        Way {
            leaves_the_review: false,
            name: "Down in the list",
            go: |cx, handle| press(cx, handle, "down"),
        },
        Way {
            leaves_the_review: false,
            name: "End in the list",
            go: |cx, handle| press(cx, handle, "end"),
        },
        Way {
            leaves_the_review: false,
            name: "the pointer on another row",
            go: |cx, handle| open_file(cx, handle, LONG_B),
        },
        Way {
            leaves_the_review: false,
            name: "] in the diff",
            go: |cx, handle| {
                press(cx, handle, "enter");
                press(cx, handle, "]");
            },
        },
        Way {
            leaves_the_review: false,
            name: "n past the file's last change",
            go: |cx, handle| {
                press(cx, handle, "enter");
                press(cx, handle, "n");
            },
        },
        Way {
            leaves_the_review: false,
            name: "Go to file",
            go: |cx, handle| {
                cx.update_window(handle, |_, window, cx| {
                    window.press("secondary-g", cx);
                    window.render_frame(cx);
                    window.input("long", cx);
                    window.render_frame(cx);
                    window.press("enter", cx);
                })
                .expect("go to a file");
                settle_frames(cx, handle);
            },
        },
        Way {
            leaves_the_review: true,
            name: "switching to tip to tip",
            go: |cx, handle| {
                open_comparison(cx, handle);
                cx.update_window(handle, |_, window, cx| {
                    support::choose_reading(window, cx, "proofread-branch-mode/tip-to-tip")
                })
                .expect("choose what it is compared with");
                settle_until(cx, handle, |window, _| {
                    support::is_chosen(window, "proofread-branch-mode/tip-to-tip")
                });
                settle_frames(cx, handle);
            },
        },
        Way {
            leaves_the_review: true,
            name: "opening something else, which closes the review",
            go: |cx, handle| {
                support::run_command_via(cx, handle, "Open sample review");
                settle_frames(cx, handle);
            },
        },
        Way {
            leaves_the_review: true,
            name: "starting another review",
            go: |cx, handle| {
                compare(cx, handle, "main", "extra");
                settle_frames(cx, handle);
            },
        },
    ]
}

#[gpui_kit::test]
fn every_way_of_moving_off_a_file_marks_it_after_its_end_was_shown(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    for way in ways_off_a_file() {
        let data = Data::preferring("automatic");
        let mut app = cx.new_app();
        let handle = data.open(&mut app);
        review_automatically(&mut app, handle, &fixture);
        (way.go)(&mut app, handle);
        assert!(
            coverage_text(&data).contains("\"automatic\""),
            "{}: the file left was marked and kept",
            way.name
        );
        if !way.leaves_the_review {
            app.update_window(handle, |_, window, _| {
                assert!(
                    sees(window, &automatically(SHORT_A)),
                    "{}: {:#?}",
                    way.name,
                    rows(window)
                );
            })
            .expect("the row says who marked it");
        }
    }
}

#[gpui_kit::test]
fn leaving_the_review_by_the_reviewers_action_marks_the_file_it_was_on_in_that_review(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    compare(cx, handle, "main", "extra");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("0 of 1 reviewed"),
            "the other review has marks of its own: {:#?}",
            rows(window)
        );
    })
    .expect("another review");
    compare(cx, handle, "main", "topic");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 reviewed · 1 automatically")
        );
    })
    .expect("the first review kept the mark made as it was left");
}

fn quitting_with_a_file_on_screen_marks_nothing_and_the_file_can_still_be_left_later(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    settle_frames(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(total(window).as_deref(), Some("0 of 7 reviewed"));
        })
        .expect("nothing was marked by quitting");
    assert!(!coverage_text(&data).contains("automatic"));
    press(&mut restarted, reopened, "down");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees(window, &automatically(SHORT_A)));
        })
        .expect("marked in the new run");
}
in_both_scrolls!(quitting_with_a_file_on_screen_marks_nothing_and_the_file_can_still_be_left_later);

fn an_automatic_mark_is_told_apart_and_unmarked_like_any_other_and_not_made_again_on_leaving(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    press(cx, handle, "down");
    open_file(cx, handle, &automatically(SHORT_A));
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let state = file_state(window, "a-short.txt").unwrap_or_default();
        assert!(
            state.starts_with("Reviewed automatically, after its end was shown · 20")
                && state.ends_with(" UTC"),
            "{state}"
        );
        let lane = label_of_text(window, &state);
        assert!(lane, "the row's lane says the same in words");
        assert_eq!(
            window.find("proofread-file-reviewed/a-short.txt").checked(),
            Some(true),
            "the header's control says it is Reviewed, and unmarks it"
        );
        assert!(
            is_collapsed(window, "a-short.txt"),
            "an automatic mark collapses the file like any other"
        );
        assert!(
            visible_labels(window)
                .iter()
                .any(|label| label.starts_with("Reviewed automatically, after its end was shown")),
            "and the header says so in words"
        );
    })
    .expect("attribution");

    // One file at a time, clicking back on the first file left the second,
    // whose end was on screen, so that one is marked too. In the one scroll
    // the second has not scrolled out of the top, so it is not.
    let others = usize::from(scroll == Scroll::Single);
    let counted = |marked: usize| {
        if marked > 0 {
            Some(format!("{marked} of 7 reviewed · {marked} automatically"))
        } else {
            Some("0 of 7 reviewed".to_owned())
        }
    };
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), counted(others).as_deref());
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A));
        assert_eq!(rule(window).as_deref(), Some("Unmarked: not re-marked"));
    })
    .expect("unmarked");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        let second = if scroll == Scroll::Single {
            automatically(SHORT_A2)
        } else {
            SHORT_A2.to_owned()
        };
        assert_eq!(selected_row(window).as_deref(), Some(second.as_str()));
        assert!(
            !sees(window, &automatically(SHORT_A)),
            "{:#?}",
            rows(window)
        );
        assert_eq!(total(window).as_deref(), counted(others).as_deref());
    })
    .expect("not marked again");
    press(cx, handle, "up");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
        assert_eq!(total(window).as_deref(), counted(others + 1).as_deref());
    })
    .expect("a later visit marks it again");
}
in_both_scrolls!(
    an_automatic_mark_is_told_apart_and_unmarked_like_any_other_and_not_made_again_on_leaving
);

fn label_of_text(window: &Window, state: &str) -> bool {
    window
        .find_all_by_role(Role::Label)
        .iter()
        .any(|element| element.label() == Some(state))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scroll {
    Continuous,
    Single,
}

fn read_as(cx: &mut TestAppContext, handle: AnyWindowHandle, scroll: Scroll) {
    let id = match scroll {
        Scroll::Continuous => "proofread-files-view-continuous",
        Scroll::Single => "proofread-files-view-single",
    };
    cx.update_window(handle, |_, window, cx| {
        support::choose_reading(window, cx, id)
    })
    .expect("choose how the files are shown");
    settle_frames(cx, handle);
}

fn review_reading(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    fixture: &Fixture,
    scroll: Scroll,
) {
    review_topic(cx, handle, fixture);
    read_as(cx, handle, scroll);
}

fn restart_auto(cx: &mut TestAppContext, data: &Data) -> (TestAppContext, AnyWindowHandle) {
    let (mut restarted, reopened) = reopen_topic(cx, data);
    settle_frames(&mut restarted, reopened);
    (restarted, reopened)
}

fn switching_modes(cx: &mut TestAppContext, scroll: Scroll) {
    let fixture = auto_fixture();
    let data = Data::preferring("manual");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);

    open_file(cx, handle, SHORT_A2);
    settle_frames(cx, handle);
    open_file(cx, handle, LONG_B);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 7 reviewed"));
        assert!(
            window.try_find("proofread-coverage-rule").is_none(),
            "Manual has no rule to tell"
        );
    })
    .expect("Manual marks nothing by moving on");

    data.prefer("automatic");
    let (mut automatic, window) = restart_auto(cx, &data);
    open_file(&mut automatic, window, SHORT_A2);
    settle_frames(&mut automatic, window);
    open_file(&mut automatic, window, LONG_B);
    settle_frames(&mut automatic, window);
    automatic
        .update_window(window, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("1 of 7 reviewed · 1 automatically"),
                "{scroll:?}"
            );
            assert!(sees(window, &automatically(SHORT_A2)));
            assert!(
                sees(window, SHORT_A),
                "the file seen under Manual is not marked"
            );
        })
        .expect("only the visit under Automatic counts");

    data.prefer("manual");
    let (mut manual, window) = restart_auto(&mut automatic, &data);
    open_file(&mut manual, window, &automatically(SHORT_A2));
    open_file(&mut manual, window, SHORT_A);
    open_file(&mut manual, window, &automatically(SHORT_A2));
    settle_frames(&mut manual, window);
    manual
        .update_window(window, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("1 of 7 reviewed · 1 automatically")
            );
            assert!(sees(window, SHORT_A), "no new automatic mark under Manual");
            assert!(
                file_state(window, "a2-short.txt")
                    .unwrap_or_default()
                    .starts_with("Reviewed automatically")
            );
        })
        .expect("Manual keeps what Automatic made");

    data.prefer("off");
    let (mut off, window) = restart_auto(&mut manual, &data);
    open_file(&mut off, window, SHORT_A);
    settle_frames(&mut off, window);
    open_file(&mut off, window, SHORT_A2);
    settle_frames(&mut off, window);
    open_file(&mut off, window, LONG_B);
    settle_frames(&mut off, window);
    off.update_window(window, |_, window, _| {
        assert!(total(window).is_none(), "Off shows no counter");
        assert!(window.try_find("proofread-coverage-rule").is_none());
        assert!(!sees_part(window, "reviewed automatically"), "no marks");
    })
    .expect("Off hides");

    data.prefer("automatic");
    let (mut again, window) = restart_auto(&mut off, &data);
    open_file(&mut again, window, LONG_B);
    settle_frames(&mut again, window);
    again
        .update_window(window, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("1 of 7 reviewed · 1 automatically")
            );
            assert!(sees(window, &automatically(SHORT_A2)));
            assert!(sees(window, SHORT_A), "seen while Off, never marked");
        })
        .expect("Off collected nothing");
}

#[gpui_kit::test]
fn switching_modes_changes_only_what_is_marked_from_then_on_in_one_file_at_a_time(
    cx: &mut TestAppContext,
) {
    switching_modes(cx, Scroll::Single);
}

#[gpui_kit::test]
fn switching_modes_changes_only_what_is_marked_from_then_on_in_one_scroll(cx: &mut TestAppContext) {
    switching_modes(cx, Scroll::Continuous);
}

fn r_in_automatic_marks_by_the_reviewer_and_the_total_names_both_sources(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(SHORT_A)), "{:#?}", rows(window));
        assert!(!sees(window, &automatically(SHORT_A)));
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A2));
        assert_eq!(total(window).as_deref(), Some("1 of 7 reviewed · 1 by you"));
    })
    .expect("a manual mark, whatever the end showed");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 7 reviewed · 1 by you · 1 automatically")
        );
        assert!(
            sees(window, &reviewed(SHORT_A)),
            "the earlier mark keeps its source"
        );
    })
    .expect("both sources are counted and named");
}
in_both_scrolls!(r_in_automatic_marks_by_the_reviewer_and_the_total_names_both_sources);

fn reading_writing_and_opening_panels_never_mark_by_themselves(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    for key in ["enter", "?", "escape"] {
        press(cx, handle, key);
    }
    write_finding(cx, handle, "A question about the short file.");
    support::open_list_tab_in(cx, handle, 1);
    support::open_list_tab_in(cx, handle, 0);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected_row(window).as_deref(),
            Some(&*format!("{SHORT_A}, 1 finding"))
        );
        assert_eq!(total(window).as_deref(), Some("0 of 7 reviewed"));
        assert_eq!(rule(window).as_deref(), Some("End shown: marks on leaving"));
    })
    .expect("nothing was marked yet");
    assert!(data.coverage_files().is_empty());
    open_file(cx, handle, SHORT_A2);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 reviewed · 1 automatically")
        );
    })
    .expect("only moving on marks");
}
in_both_scrolls!(reading_writing_and_opening_panels_never_mark_by_themselves);

fn automatic_marks_and_both_sources_are_there_after_a_restart(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    press(cx, handle, "down");
    press(cx, handle, "r");
    let before = cx
        .update_window(handle, |_, window, _| open_state(window))
        .expect("state");
    drop(before);
    open_file(cx, handle, &automatically(SHORT_A));
    let marked_at = cx
        .update_window(handle, |_, window, _| {
            file_state(window, "a-short.txt").unwrap_or_default()
        })
        .expect("when");

    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        support::can_compare(window)
    });
    compare(&mut restarted, reopened, "main", "topic");
    settle_frames(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("2 of 7 reviewed · 1 by you · 1 automatically")
            );
            assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
            assert!(sees(window, &reviewed(SHORT_A2)));
        })
        .expect("both marks, with their sources");
    open_file(&mut restarted, reopened, &automatically(SHORT_A));
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                file_state(window, "a-short.txt").as_deref(),
                Some(marked_at.as_str())
            );
        })
        .expect("the time is as it was");
}
in_both_scrolls!(automatic_marks_and_both_sources_are_there_after_a_restart);

fn open_state(window: &Window) -> Option<String> {
    total(window)
}

#[gpui_kit::test]
fn the_diff_keeps_at_least_half_the_window_in_automatic(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(768.)),
    );
    review_automatically(cx, handle, &fixture);
    for row in [SHORT_A, BIN_D] {
        open_file(cx, handle, row);
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let half = window.viewport_size().height / 2.;
            let body = window.find("diff-body").bounds();
            assert!(body.size.height >= half, "{row}: {body:?}");
            assert!(
                window.try_find("proofread-coverage-strip").is_none(),
                "no strip takes the diff's room"
            );
        })
        .expect("measure");
    }
}

fn two_file_pull_request() -> PullRequest {
    let mut pr = pull_request();
    pr.files.push(PrFile {
        path: "src/main.rs",
        previous: None,
        status: "modified",
        old: Some("fn main() {}\n"),
        new: Some("fn main() { run(); }\n"),
    });
    pr
}

#[gpui_kit::test]
fn automatic_coverage_of_a_pull_request_is_private_and_comes_back_after_a_restart(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([two_file_pull_request()]);
    let data = Data::preferring("automatic");
    let handle = data.open_with(pull_request_sources(&data, &github.url()), cx);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1104.), gpui_kit::px(900.)),
    );
    open_pull_request(cx, handle);
    settle_frames(cx, handle);
    let opened = github.received().len();
    open_file(cx, handle, "Modified: src/main.rs");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(LIB)), "{:#?}", rows(window));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 2 reviewed · 1 automatically")
        );
    })
    .expect("marked on leaving");
    // The second file is read and marked by hand, so that a restart finds
    // every file settled and the window being reopened leaves nothing to mark.
    settle_frames(cx, handle);
    press(cx, handle, "r");
    assert_eq!(
        github.received().len(),
        opened,
        "moving between files made no request to the forge"
    );
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.method == "GET")
    );

    let mut restarted = cx.new_app();
    let reopened = data.open_with(pull_request_sources(&data, &github.url()), &mut restarted);
    open_pull_request(&mut restarted, reopened);
    settle_frames(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees(window, &automatically(LIB)));
            assert!(sees(window, &reviewed("Modified: src/main.rs")));
            assert_eq!(
                total(window).as_deref(),
                Some("2 of 2 reviewed · 1 by you · 1 automatically")
            );
        })
        .expect("the pull request's marks with their sources");
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.method == "GET")
    );
}

type Files<'a> = Vec<(&'a str, &'a [u8], u32)>;

const PLAIN: u32 = 0o100_644;
const EXECUTABLE: u32 = 0o100_755;
const SAME_WORDS: &[u8] = b"same words\n";
const LOGO_BEFORE: &[u8] = &[0, 1, 2, 3, 255];
const LOGO_AFTER: &[u8] = &[0, 1, 2, 3, 4, 255];
const FINAL_CONTENT: &str = "its final content changed since it was marked";
const BASELINE_ONLY: &str = "only its baseline changed since it was marked; the final file is \
                             identical, but the diff against it is not";

fn main_files(lib: &str) -> Files<'_> {
    vec![
        ("src/lib.rs", lib.as_bytes(), PLAIN),
        ("moved-from.txt", SAME_WORDS, PLAIN),
        ("assets/logo.bin", LOGO_BEFORE, PLAIN),
    ]
}

fn topic_files(lib: &str) -> Files<'_> {
    vec![
        ("src/lib.rs", lib.as_bytes(), PLAIN),
        ("docs/moved.txt", SAME_WORDS, PLAIN),
        ("assets/logo.bin", LOGO_AFTER, PLAIN),
    ]
}

fn tree_with_modes<'repo>(
    repository: &'repo git2::Repository,
    files: &Files<'_>,
) -> git2::Tree<'repo> {
    let mut index = git2::Index::new().expect("an in-memory index");
    for (path, bytes, mode) in files {
        let id = repository.blob(bytes).expect("a blob");
        let mut item = entry(path, id);
        item.mode = *mode;
        index.add(&item).expect("an entry");
    }
    let id = index.write_tree_to(repository).expect("a tree");
    repository.find_tree(id).expect("the tree")
}

fn commit_on(
    fixture: &Fixture,
    branch: &str,
    parents: &[&str],
    files: &Files<'_>,
    message: &str,
) -> git2::Oid {
    let repository = git2::Repository::open(fixture.path()).expect("the repository");
    let signature = git2::Signature::new(
        "Grace",
        "grace@example.com",
        &git2::Time::new(1_709_550_000 + i64::from(rand_offset()), 0),
    )
    .expect("a signature");
    let parents: Vec<git2::Commit<'_>> = parents
        .iter()
        .map(|name| {
            repository
                .find_reference(&format!("refs/heads/{name}"))
                .and_then(|reference| reference.peel_to_commit())
                .expect("a parent tip")
        })
        .collect();
    let tree = tree_with_modes(&repository, files);
    let id = repository
        .commit(
            None,
            &signature,
            &signature,
            message,
            &tree,
            &parents.iter().collect::<Vec<_>>(),
        )
        .expect("a commit");
    repository
        .reference(&format!("refs/heads/{branch}"), id, true, message)
        .expect("move the branch");
    id
}

fn rand_offset() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn update_review(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    cx.run_until_parked();
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-revision-notice").is_some()
    });
    press(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-revision-notice").is_none()
            && window.try_find("proofread-update-summary").is_some()
    });
    settle_frames(cx, handle);
}

fn summary(window: &Window) -> String {
    label_of(window, "proofread-update-summary").expect("the update summary")
}

fn row_starting(window: &Window, row: &str) -> String {
    let rows: Vec<String> = rows(window)
        .into_iter()
        .filter(|label| label.starts_with(row))
        .collect();
    assert_eq!(rows.len(), 1, "one row starts with {row}: {rows:#?}");
    rows[0].clone()
}

fn stored_coverage(data: &Data) -> String {
    let files = data.coverage_files();
    assert_eq!(files.len(), 1);
    std::fs::read_to_string(&files[0]).expect("the coverage file")
}

fn mark_all(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for row in [BINARY, RENAMED, LIB] {
        mark_row(cx, handle, row);
    }
}

fn open_data(cx: &mut TestAppContext, fixture: &Fixture) -> (Data, AnyWindowHandle) {
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, fixture);
    (data, handle)
}

#[gpui_kit::test]
fn a_content_identical_rebase_onto_a_moved_target_carries_every_mark_and_flags_nothing(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let (data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);
    let before = stored_coverage(&data);

    let mut target = main_files(LIB_BEFORE);
    target.push(("docs/notes.md", b"notes\n", PLAIN));
    commit_on(&fixture, "main", &["main"], &target, "Add notes");
    let mut rebased = topic_files(LIB_AFTER);
    rebased.push(("docs/notes.md", b"notes\n", PLAIN));
    commit_on(
        &fixture,
        "topic",
        &["main"],
        &rebased,
        "Propose changes, rebased",
    );
    update_review(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("3 of 3 reviewed · 3 by you"),
            "no word about files needing another look"
        );
        for row in [BINARY, RENAMED, LIB] {
            assert!(sees(window, &reviewed(row)), "{row} stays reviewed");
        }
        let text = summary(window);
        assert!(
            text.contains("no file's changes differ from before"),
            "{text}"
        );
        assert!(!text.contains("another look"), "{text}");
        assert!(!sees_part(window, "Look again"));
    })
    .expect("everything carried");
    assert_eq!(stored_coverage(&data), before, "the marks were not touched");
}

#[gpui_kit::test]
fn an_unrelated_push_flags_only_the_covered_file_it_touched(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);

    let mut pushed = topic_files("fn rewritten() {}\n");
    pushed.push(("extra.txt", b"new\n", PLAIN));
    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &pushed,
        "Edit the library, add a file",
    );
    update_review(cx, handle);

    let flagged = format!("needs another look: {FINAL_CONTENT}");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 4 reviewed · 2 by you · 1 needs another look")
        );
        assert!(sees(window, &reviewed(BINARY)));
        assert!(sees(window, &reviewed(RENAMED)));
        let lib = row_starting(window, "Modified: src/lib.rs");
        assert_eq!(
            lib,
            format!("Modified: src/lib.rs, changed since your last read, {flagged}"),
            "one statement: updated and needing another look"
        );
        let new = row_starting(window, "Added: extra.txt");
        assert!(!new.contains("another look"), "{new}");
        let text = summary(window);
        assert!(
            text.contains("2 files changed since your last read"),
            "{text}"
        );
        assert!(
            text.contains("1 file you had reviewed changed and needs another look"),
            "{text}"
        );
        assert!(sees_part(
            window,
            "Changed since your last read; you had reviewed it and it needs another look"
        ));
    })
    .expect("the touched covered file is flagged");

    click_id(cx, handle, "proofread-update-clear");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-update-summary").is_none());
        assert_eq!(
            row_starting(window, "Modified: src/lib.rs"),
            format!("Modified: src/lib.rs, {flagged}")
        );
        assert!(sees_part(
            window,
            "You had reviewed it and it needs another look"
        ));
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 4 reviewed · 2 by you · 1 needs another look")
        );
    })
    .expect("still flagged without the update's markers");

    open_file(cx, handle, &format!("{LIB}, {flagged}"));
    cx.update_window(handle, |_, window, _| {
        let state = file_state(window, "src/lib.rs").expect("the file's state");
        assert!(
            state.starts_with(&format!("Needs another look: {FINAL_CONTENT}.")),
            "{state}"
        );
        assert!(
            state.contains("Earlier mark by you, manually · "),
            "{state}"
        );
    })
    .expect("attribution of the earlier mark");

    open_file(cx, handle, &reviewed(BINARY));
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected_row(window).as_deref(),
            Some(format!("{LIB}, {flagged}").as_str())
        );
    })
    .expect("r stops at the file that needs another look");
    mark_row(cx, handle, "Added: extra.txt");
    open_file(cx, handle, &format!("{LIB}, {flagged}"));

    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(row_starting(window, "Modified: src/lib.rs"), LIB);
        assert_eq!(total(window).as_deref(), Some("3 of 4 reviewed · 3 by you"));
    })
    .expect("unmarked");
    assert_eq!(stored_coverage(&data).matches("\"by\"").count(), 3);
    press(cx, handle, "r");
    assert_eq!(
        stored_coverage(&data).matches("\"by\"").count(),
        4,
        "the earlier mark of the library was removed, then the new one added"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)));
    })
    .expect("covered again");
}

#[gpui_kit::test]
fn a_change_that_returns_to_what_was_marked_counts_again(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);
    let before = stored_coverage(&data);

    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &topic_files("fn rewritten() {}\n"),
        "Rewrite the library",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 3 reviewed · 2 by you · 1 needs another look")
        );
    })
    .expect("flagged");

    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &topic_files(LIB_AFTER),
        "Put the library back",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("3 of 3 reviewed · 3 by you"));
        assert!(
            row_starting(window, "Modified: src/lib.rs").ends_with(", reviewed"),
            "{:#?}",
            rows(window)
        );
        assert!(!summary(window).contains("another look"));
    })
    .expect("the mark counts again");
    assert_eq!(stored_coverage(&data), before);
}

#[gpui_kit::test]
fn a_changed_baseline_with_an_identical_final_file_is_flagged_and_says_so(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);

    let edited_main =
        "fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\nfn five() {}\nfn zero() {}\n";
    commit_on(
        &fixture,
        "main",
        &["main"],
        &main_files(edited_main),
        "Edit the library",
    );
    commit_on(
        &fixture,
        "topic",
        &["main"],
        &topic_files(LIB_AFTER),
        "Rebase",
    );
    update_review(cx, handle);

    let flagged = format!("needs another look: {BASELINE_ONLY}");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            row_starting(window, "Modified: src/lib.rs"),
            format!("Modified: src/lib.rs, changed since your last read, {flagged}")
        );
        assert!(sees(window, &reviewed(BINARY)));
        assert!(sees(window, &reviewed(RENAMED)));
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 3 reviewed · 2 by you · 1 needs another look")
        );
        assert!(
            summary(window).contains("1 file you had reviewed changed and needs another look"),
            "{}",
            summary(window)
        );
    })
    .expect("the baseline change is flagged");
    open_file(
        cx,
        handle,
        &format!("{LIB}, changed since your last read, {flagged}"),
    );
    cx.update_window(handle, |_, window, _| {
        let state = file_state(window, "src/lib.rs").expect("state");
        assert!(state.contains("the final file is identical"), "{state}");
    })
    .expect("said plainly");
    assert!(stored_coverage(&data).contains("src/lib.rs"));
}

#[gpui_kit::test]
fn tip_to_tip_flags_a_changed_target_tip_under_an_identical_final_file(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (_data, handle) = open_data(cx, &fixture);
    open_comparison(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::choose_reading(window, cx, "proofread-branch-mode/tip-to-tip")
    })
    .expect("choose what it is compared with");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    support::show_files(cx, handle);
    mark_all(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("3 of 3 reviewed · 3 by you"));
    })
    .expect("marked at the tips");

    let edited_main =
        "fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\nfn five() {}\nfn zero() {}\n";
    commit_on(
        &fixture,
        "main",
        &["main"],
        &main_files(edited_main),
        "Edit the library",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            row_starting(window, "Modified: src/lib.rs"),
            format!(
                "Modified: src/lib.rs, changed since your last read, needs another look: \
                 {BASELINE_ONLY}"
            )
        );
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 3 reviewed · 2 by you · 1 needs another look")
        );
    })
    .expect("flagged in tip-to-tip");
}

#[gpui_kit::test]
fn a_renamed_covered_file_is_flagged_on_its_new_row_and_the_old_mark_is_not_counted(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let (_data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);
    let mut renamed = topic_files(LIB_AFTER);
    renamed[0].0 = "src/library.rs";
    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &renamed,
        "Rename the library",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = row_starting(window, "Renamed from src/lib.rs");
        assert!(
            row.ends_with("needs another look: the file was renamed or moved since it was marked"),
            "{row}"
        );
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 3 reviewed · 2 by you · 1 needs another look"),
            "the old mark is not counted"
        );
        let text = summary(window);
        assert!(
            text.contains("1 file you had reviewed changed and needs another look"),
            "{text}"
        );
        assert!(!text.contains("no longer in the review"), "{text}");
    })
    .expect("renamed file flagged on its new row");
}

#[gpui_kit::test]
fn a_mode_change_alone_invalidates_the_mark(cx: &mut TestAppContext) {
    let fixture = fixture();
    let (_data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);
    let mut executable = topic_files(LIB_AFTER);
    executable[0].2 = EXECUTABLE;
    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &executable,
        "Make the library executable",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = row_starting(window, "Modified: src/lib.rs");
        assert!(
            row.ends_with("needs another look: its file mode changed since it was marked"),
            "{row}"
        );
    })
    .expect("mode-only change flagged");
}

#[gpui_kit::test]
fn a_covered_file_that_left_the_review_is_named_not_flagged_and_its_mark_is_kept(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let (data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);

    let mut files = topic_files(LIB_AFTER);
    files[2].1 = LOGO_BEFORE;
    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &files,
        "Leave the logo alone",
    );
    update_review(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 2 reviewed · 2 by you"),
            "a file that left is counted in no total"
        );
        let text = summary(window);
        assert!(text.contains("1 file left the review"), "{text}");
        assert!(
            text.contains("1 file you had reviewed is no longer in the review"),
            "{text}"
        );
        assert!(!text.contains("another look"), "{text}");
        assert!(!sees_part(window, "logo.bin"));
    })
    .expect("the departure is told");
    assert!(
        stored_coverage(&data).contains("assets/logo.bin"),
        "the mark of the file that left is kept"
    );
}

#[gpui_kit::test]
fn off_during_an_update_shows_nothing_erases_nothing_and_turning_on_shows_the_truth(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let (data, handle) = open_data(cx, &fixture);
    mark_all(cx, handle);
    let before = stored_coverage(&data);
    data.prefer("off");
    let (mut off, handle) = reopen_topic(cx, &data);

    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &topic_files("fn rewritten() {}\n"),
        "Rewrite the library",
    );
    update_review(&mut off, handle);
    off.update_window(handle, |_, window, _| {
        assert!(total(window).is_none());
        let everything = visible_labels(window).join("\n");
        for word in ["another look", "Look again", "reviewed"] {
            assert!(
                !everything.contains(word),
                "coverage is off, yet {word} is said:\n{everything}"
            );
        }
        assert!(
            summary(window).contains("1 file changed since your last read"),
            "the update's own words stay: {}",
            summary(window)
        );
    })
    .expect("silent while off");
    assert_eq!(
        stored_coverage(&data),
        before,
        "nothing was erased or added"
    );

    data.prefer("manual");
    let mut on = off.new_app();
    let again = data.open(&mut on);
    settle_until(&mut on, again, |window, _| total(window).is_some());
    settle_frames(&mut on, again);
    on.update_window(again, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 3 reviewed · 2 by you · 1 needs another look")
        );
        assert!(
            row_starting(window, "Modified: src/lib.rs").contains("needs another look"),
            "{:#?}",
            rows(window)
        );
        assert!(
            sees(window, "fn rewritten() {}") && !is_collapsed(window, "src/lib.rs"),
            "the file that needs another look is open, its lines on screen"
        );
        assert!(
            sees_part(window, "Needs another look: its final content changed"),
            "and it says why"
        );
    })
    .expect("the truth once coverage is back");
    assert_eq!(stored_coverage(&data), before);
}

fn auto_topic(b_long: &str, a_short: &'static [u8]) -> Files<'static> {
    let c_mid: &'static str = Box::leak(numbered(400, 10, true).into_boxed_str());
    let b_long: &'static str = Box::leak(b_long.to_owned().into_boxed_str());
    vec![
        ("a-short.txt", a_short, PLAIN),
        ("a2-short.txt", b"up\nDOWN\nleft\n", PLAIN),
        ("b-long.txt", b_long.as_bytes(), PLAIN),
        ("c-mid.txt", c_mid.as_bytes(), PLAIN),
        ("d.bin", &[0, 1, 2, 3, 4, 255], PLAIN),
        ("e-moved.txt", SAME_WORDS, PLAIN),
        ("f-short.txt", b"red\nGREEN\nblue\n", PLAIN),
    ]
}

fn an_end_seen_before_an_update_never_marks_what_the_update_changed(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    open_file(cx, handle, LONG_B);
    read_file_to_its_end(cx, handle, scroll);

    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &auto_topic(&numbered(400, 7, true), b"ONE\nTWO\nthree\n"),
        "Edit two files",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            selected_row(window)
                .as_deref()
                .is_some_and(|row| row.starts_with(LONG_B)),
            "the reviewer is on the changed long file, at its top"
        );
        let short = row_starting(window, SHORT_A);
        assert!(
            short.ends_with("needs another look: its final content changed since it was marked"),
            "an automatic mark is invalidated like a manual one: {short}"
        );
    })
    .expect("the update landed at the top of the changed long file");

    open_file(cx, handle, SHORT_F);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let long = row_starting(window, LONG_B);
        assert!(
            !long.contains("reviewed") && !long.contains("another look"),
            "the end painted for the old change covers nothing: {long}"
        );
    })
    .expect("not marked");
    assert!(
        !stored_coverage(&data).contains("b-long.txt"),
        "no mark of any kind for the file the update changed"
    );
}
in_both_scrolls!(an_end_seen_before_an_update_never_marks_what_the_update_changed);

fn an_end_seen_before_an_update_still_counts_for_a_file_the_update_left_identical(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = auto_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    open_file(cx, handle, LONG_C);
    read_file_to_its_end(cx, handle, scroll);

    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &auto_topic(&numbered(400, 7, true), b"one\nTWO\nthree\n"),
        "Edit the other long file",
    );
    update_review(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            selected_row(window)
                .as_deref()
                .is_some_and(|row| row.starts_with(LONG_C)),
            "the reviewer is still where they were"
        );
    })
    .expect("the place is kept");
    open_file(cx, handle, SHORT_F);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            row_starting(window, LONG_C).ends_with(", reviewed automatically"),
            "{:#?}",
            rows(window)
        );
    })
    .expect("an identical change keeps the end that was seen");
}
in_both_scrolls!(an_end_seen_before_an_update_still_counts_for_a_file_the_update_left_identical);

#[gpui_kit::test]
fn in_one_scroll_the_file_and_change_are_kept_across_an_update_that_left_the_file_identical(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, LONG_C);
    settle_frames(cx, handle);
    let place = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, _| {
            (
                selected_row(window),
                support::change_indicator(window),
                label_of(window, "proofread-file-indicator"),
            )
        })
        .expect("where the reviewer is")
    };
    let before = place(cx);
    assert!(
        before
            .0
            .as_deref()
            .is_some_and(|row| row.starts_with(LONG_C)),
        "{before:?}"
    );

    commit_on(
        &fixture,
        "topic",
        &["topic"],
        &auto_topic(&numbered(400, 7, true), b"one\nTWO\nthree\n"),
        "Edit the other long file",
    );
    update_review(cx, handle);
    assert_eq!(
        place(cx),
        before,
        "the file and the change the reviewer was at are where they were"
    );
}

fn choose(cx: &mut TestAppContext, view: &Entity<Proofread>, mode: CoverageMode) {
    cx.update(|cx| {
        let preferences = view.read(cx).preferences().clone();
        preferences.update(cx, |preferences, cx| preferences.set(&COVERAGE, &mode, cx));
    });
}

fn running(cx: &mut TestAppContext, view: &Entity<Proofread>) -> CoverageMode {
    cx.update(|cx| view.read(cx).preferences().read(cx).get(&COVERAGE))
}

#[gpui_kit::test]
fn an_edit_made_outside_applies_to_the_open_review_when_the_window_has_the_focus_again(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, LIB);
    let marks = coverage_text(&data);

    data.prefer("off");
    support::refocus(cx, handle);
    settle_until(cx, handle, |window, _| {
        total(window).is_none() && is_open(window, "src/lib.rs")
    });

    std::fs::write(data.saved_preferences(), "{ half an ed").expect("a file being edited");
    support::refocus(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(total(window).is_none(), "the last good value stays");
    })
    .expect("a document that does not parse");

    data.prefer("manual");
    support::refocus(cx, handle);
    settle_until(cx, handle, |window, _| {
        total(window).as_deref() == Some("1 of 3 reviewed · 1 by you")
            && is_collapsed(window, "src/lib.rs")
    });
    assert_eq!(coverage_text(&data), marks, "no mark was touched");
}

#[gpui_kit::test]
fn a_managed_mode_wins_and_a_change_over_it_stands_until_the_declaration_changes(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::preferring("automatic");
    support::declare(data.dir.path(), "managed.json", "manual");
    let saved = std::fs::read_to_string(data.saved_preferences()).expect("the document");
    let (handle, view) = data.open_view(data.sources(), cx);
    review_topic(cx, handle, &fixture);
    let counts = |window: &Window| sees_part(window, "Not reviewed");
    cx.update_window(handle, |_, window, _| {
        assert!(counts(window) && rule(window).is_none());
    })
    .expect("the managed mode");

    // Neither the default nor what a file says, so that only the change shows this.
    choose(cx, &view, CoverageMode::Off);
    settle_until(cx, handle, |window, _| !counts(window));
    support::refocus(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!counts(window), "the declaration is the same");
    })
    .expect("the focus is back");
    compare(cx, handle, "main", "extra");
    settle_until(cx, handle, |window, _| {
        sees(window, LIB) && !sees(window, BINARY)
    });
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(!counts(window), "the next review keeps the change");
    })
    .expect("another review");

    support::declare(data.dir.path(), "managed.json", "automatic");
    support::refocus(cx, handle);
    assert_eq!(running(cx, &view), CoverageMode::Automatic);
    assert_eq!(
        std::fs::read_to_string(data.saved_preferences()).expect("the document"),
        saved,
        "nothing managed is saved"
    );
}

#[gpui_kit::test]
fn in_one_scroll_only_what_is_read_after_the_switch_to_automatic_is_marked(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    for before in [CoverageMode::Manual, CoverageMode::Off] {
        let data = Data::preferring(before.token());
        let mut app = cx.new_app();
        let (handle, view) = data.open_view(data.sources(), &mut app);
        review_reading(&mut app, handle, &fixture, Scroll::Continuous);
        if before == CoverageMode::Manual {
            open_file(&mut app, handle, SHORT_A2);
            press(&mut app, handle, "r");
            open_file(&mut app, handle, &reviewed(SHORT_A2));
            press(&mut app, handle, "u");
            settle_frames(&mut app, handle);
        }
        open_file(&mut app, handle, LONG_B);
        settle_frames(&mut app, handle);
        let marks = coverage_text(&data);

        choose(&mut app, &view, CoverageMode::Automatic);
        settle_frames(&mut app, handle);
        app.update_window(handle, |_, window, _| {
            assert_eq!(rule(window).as_deref(), Some("End not shown yet"));
            assert_eq!(
                total(window).as_deref(),
                Some("0 of 7 reviewed"),
                "{before:?}: {:#?}",
                rows(window)
            );
        })
        .expect("nothing is marked by the switch");
        assert_eq!(coverage_text(&data), marks, "{before:?}");

        scroll_until(&mut app, handle, 200., "the next file", |window| {
            selected_row(window).as_deref() == Some(LONG_C)
        });
        settle_frames(&mut app, handle);
        app.update_window(handle, |_, window, _| {
            assert!(sees(window, &automatically(LONG_B)), "{:#?}", rows(window));
            assert_eq!(
                total(window).as_deref(),
                Some("1 of 7 reviewed · 1 automatically"),
                "{before:?}"
            );
        })
        .expect("a file read after the switch is marked");
    }
}

#[gpui_kit::test]
fn a_close_waits_for_a_changed_preference_to_be_saved(cx: &mut TestAppContext) {
    let data = Data::new();
    let (handle, view) = data.open_view(data.sources(), cx);
    cx.run_until_parked();
    choose(cx, &view, CoverageMode::Off);
    drop(view);
    let mut visual = VisualTestContext::from_window(handle, cx);
    assert!(!visual.simulate_close(), "the save is on its way to disk");
    assert!(!data.saved_preferences().exists());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !visual.windows().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the window did not close"
        );
        visual.run_until_parked();
    }
    let mut restarted = cx.new_app();
    let (_, view) = data.open_view(data.sources(), &mut restarted);
    assert_eq!(running(&mut restarted, &view), CoverageMode::Off);
}

#[gpui_kit::test]
fn a_preferences_document_beside_the_state_file_is_not_read(cx: &mut TestAppContext) {
    let data = Data::new();
    std::fs::create_dir_all(data.dir.path().join("state")).expect("the state directory");
    std::fs::write(
        data.dir.path().join("state/preferences.json"),
        "{\"version\": 1, \"coverage\": \"off\"}",
    )
    .expect("the document of an earlier build");
    let (_, view) = data.open_view(data.sources(), cx);
    assert_eq!(running(cx, &view), CoverageMode::Manual);
}

const OWN_CONFIG: &str = "PROOFREAD_TEST_OWN_CONFIG";

/// The test runs itself again in an environment whose config directory must
/// stay as it is, since a test cannot change its own environment.
#[gpui_kit::test]
fn no_window_but_the_launched_one_touches_the_reviewers_own_preferences(cx: &mut TestAppContext) {
    if std::env::var_os(OWN_CONFIG).is_some() {
        every_entry_point_changes_the_mode(cx);
        return;
    }
    let home = TempDir::new().expect("a home");
    let own = home.path().join(".config/proofread");
    std::fs::create_dir_all(&own).expect("the config directory");
    let text = "{\"version\": 1, \"coverage\": \"off\"}";
    std::fs::write(own.join("preferences.json"), text).expect("the reviewer's preferences");
    let name = std::thread::current().name().expect("a name").to_owned();
    let output = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", &name])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env(OWN_CONFIG, "1")
        .output()
        .expect("run this test again");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let held: Vec<_> = std::fs::read_dir(&own)
        .expect("the config directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(held, ["preferences.json"]);
    assert_eq!(
        std::fs::read_to_string(own.join("preferences.json")).expect("the document"),
        text
    );
}

fn every_entry_point_changes_the_mode(cx: &mut TestAppContext) {
    use support::Entry;
    let data = Data::new();
    let fixture = fixture();
    let store = || Some(StateStore::at(data.dir.path().join("state/workspace.json")));
    for (entry, saves) in [
        (Entry::Default, false),
        (Entry::Sources(data.sources()), false),
        (Entry::NoStateDirectory(data.sources()), false),
        (Entry::State(data.sources(), None), false),
        (Entry::State(data.sources(), store()), true),
        (
            Entry::Repository(data.sources(), store(), fixture.path().to_path_buf()),
            true,
        ),
    ] {
        let _ = std::fs::remove_file(data.saved_preferences());
        let mut app = cx.new_app();
        app.update(proofread::init);
        let (_, view) = support::open_app(&mut app, entry);
        assert_eq!(running(&mut app, &view), CoverageMode::Manual);
        choose(&mut app, &view, CoverageMode::Automatic);
        app.run_until_parked();
        assert_eq!(running(&mut app, &view), CoverageMode::Automatic);
        assert_eq!(data.saved_preferences().exists(), saves);
    }
}

/// `a-spaced.txt` has a line indented anew and one edited, the other two one
/// edited line each.
fn spaced_fixture() -> Fixture {
    let dir = TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let commit = |branch: &str, spaced: &[u8], plain: &[u8], parents: &[&git2::Commit<'_>]| {
        let tree = tree(
            &repository,
            &[
                ("a-spaced.txt", spaced),
                ("b-plain.txt", plain),
                ("c-last.txt", plain),
            ],
        );
        repository
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                branch,
                &tree,
                parents,
            )
            .expect("a commit")
    };
    let root = commit("main", b"one\ntwo\nthree\nfour\n", b"up\ndown\n", &[]);
    let root = repository.find_commit(root).expect("the root");
    commit(
        "topic",
        b"one\n  two\nthree\nFOUR\n",
        b"up\nDOWN\n",
        &[&root],
    );
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root);
    Fixture { dir }
}

const SPACED: &str = "Modified: a-spaced.txt";
const UNSPACED: &str = "Modified: b-plain.txt";

fn a_file_with_hidden_whitespace_is_marked_by_hand_alone(cx: &mut TestAppContext, scroll: Scroll) {
    let fixture = spaced_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    open_file(cx, handle, SPACED);
    settle_frames(cx, handle);
    let ruled = |cx: &mut TestAppContext, said: &str| {
        cx.update_window(handle, |_, window, _| {
            assert_eq!(rule(window).as_deref(), Some(said));
        })
        .expect("the rule at the file");
    };
    let leave_and_come_back = |cx: &mut TestAppContext| {
        for key in ["down", "down", "up", "up"] {
            press(cx, handle, key);
            settle_frames(cx, handle);
        }
    };
    ruled(cx, "End shown: marks on leaving");

    // What was read to its end counts no more once some of it is hidden.
    press(cx, handle, "w");
    settle_frames(cx, handle);
    ruled(cx, "Whitespace hidden: mark it");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-whitespace/a-spaced.txt").as_deref(),
            Some("Whitespace changes hidden on 1 line")
        );
    })
    .expect("it says how much is hidden");
    leave_and_come_back(cx);
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &automatically(SPACED)), "{:#?}", rows(window));
        assert!(
            sees(window, &automatically(UNSPACED)),
            "a file that hides nothing is marked as ever: {:#?}",
            rows(window)
        );
    })
    .expect("only the other one is marked");

    // Shown again it is read again, and then the rule is back.
    press(cx, handle, "w");
    settle_frames(cx, handle);
    ruled(cx, "End shown: marks on leaving");
    press(cx, handle, "w");
    settle_frames(cx, handle);
    ruled(cx, "Whitespace hidden: mark it");

    write_finding(cx, handle, "Why is this indented?");
    press(cx, handle, "r");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            rows(window)
                .iter()
                .any(|row| row.starts_with(SPACED) && row.ends_with(", reviewed")),
            "{:#?}",
            rows(window)
        );
    })
    .expect("marked by hand, with a finding");
}
in_both_scrolls!(a_file_with_hidden_whitespace_is_marked_by_hand_alone);

fn showing_whitespace_again_brings_the_automatic_rule_back(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let fixture = spaced_fixture();
    let data = Data::preferring("automatic");
    let handle = data.open(cx);
    review_reading(cx, handle, &fixture, scroll);
    open_file(cx, handle, SPACED);
    press(cx, handle, "w");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    settle_frames(cx, handle);
    // Shown while another file is read, it was still not read whole.
    press(cx, handle, "w");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &automatically(SPACED)), "{:#?}", rows(window));
    })
    .expect("not marked");
    press(cx, handle, "up");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(SPACED)), "{:#?}", rows(window));
    })
    .expect("marked once it was read with everything on show");
}
in_both_scrolls!(showing_whitespace_again_brings_the_automatic_rule_back);
