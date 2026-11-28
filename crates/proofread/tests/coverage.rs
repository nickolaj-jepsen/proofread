//! UI integration tests: track which changed files of a review are marked
//! Reviewed, by hand.
//!
//! Every test drives the production Proofread window as a reviewer does, against
//! a real temporary repository and an application state directory of its own.
//! A restart is a second, freshly constructed window on the same state
//! directory. Assertions are about what the reviewer can see and reach, and
//! about what a fresh workspace shows afterwards - never widget nesting.
//! Coverage is not approval: nothing here is a verdict, and nothing is sent.

mod support;

use support::github::{GitHub, PrFile, PullRequest};

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    Action as _, AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, Window,
};
use proofread::{ExtensionSources, StateStore};
use tempfile::TempDir;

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
            ("moved.txt", b"same words\n"),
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
    // A second feature from the same root: another review of the same target.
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

/// The application's own state directory, which outlives a window.
struct Data {
    dir: TempDir,
}

impl Data {
    fn new() -> Self {
        Self {
            dir: TempDir::new().expect("a temporary state directory"),
        }
    }

    fn open(&self, cx: &mut TestAppContext) -> AnyWindowHandle {
        let root = self.dir.path();
        self.open_with(
            ExtensionSources::at(root.join("plugins"), root.join("data")),
            cx,
        )
    }

    /// Open a window on this state directory with these extension sources.
    fn open_with(&self, sources: ExtensionSources, cx: &mut TestAppContext) -> AnyWindowHandle {
        cx.update(proofread::init);
        let root = self.dir.path();
        let store = StateStore::at(root.join("state").join("workspace.json"));
        let (handle, _view) = cx
            .update(|cx| proofread::open_with_state(sources, Some(store), cx))
            .expect("open the production Proofread window");
        handle
    }

    /// Every coverage file on this device.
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

    /// Every draft file on this device.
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

/// Whether some visible element is named exactly `label`.
fn sees(window: &Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

/// Whether some visible element is named with `part` in it.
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
                && let Some(label) = element.label()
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

/// Open the repository, compare `main` with `topic`, and wait for the files.
fn review_topic(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    open_repository(cx, handle, fixture);
    compare(cx, handle, "main", "topic");
}

fn open_repository(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-open-repository", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
}

/// Choose `target` and `feature` and wait for the comparison's files.
fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-compare-branches", cx);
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
            && window.try_find("proofread-branch-review").is_some()
    });
}

/// Select the file whose row is named `row`, as a reviewer clicks it.
fn open_file(cx: &mut TestAppContext, handle: AnyWindowHandle, row: &str) {
    cx.update_window(handle, |_, window, cx| {
        let element = window
            .find_all_by_label(row)
            .into_iter()
            .find(|element| element.visible())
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
const RENAMED: &str = "Renamed from moved-from.txt, no content change: moved.txt";
const LIB: &str = "Modified: src/lib.rs";

fn reviewed(row: &str) -> String {
    format!("{row}, reviewed")
}

/// Press one key and let its effects land.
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
        assert_eq!(
            label_of(window, "proofread-coverage-total").as_deref(),
            Some("1 of 3 files reviewed (1 by you, manually)")
        );
    })
    .expect("observe");
}

fn total(window: &Window) -> Option<String> {
    label_of(window, "proofread-coverage-total")
}

fn file_state(window: &Window) -> Option<String> {
    label_of(window, "proofread-coverage-file")
}

/// Mark `row` reviewed with the keyboard from the list, then come back to it.
fn mark_row(cx: &mut TestAppContext, handle: AnyWindowHandle, row: &str) {
    open_file(cx, handle, row);
    press(cx, handle, "r");
}

fn click_id(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| window.click(id.to_owned(), cx))
        .expect("click");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

#[gpui_kit::test]
fn a_reviewed_file_is_unmarked_without_moving_and_marking_twice_adds_nothing(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, BINARY);
    // Back on the file that was marked: marking it again adds nothing, and the
    // reviewer is moved on as before.
    open_file(cx, handle, &reviewed(BINARY));
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 3 files reviewed (1 by you, manually)")
        );
        assert_eq!(selected_row(window).as_deref(), Some(RENAMED));
    })
    .expect("marking twice");

    open_file(cx, handle, &reviewed(BINARY));
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 3 files reviewed"));
        assert_eq!(
            selected_row(window).as_deref(),
            Some(BINARY),
            "unmarking does not move"
        );
        assert!(!sees(window, &reviewed(BINARY)));
    })
    .expect("unmarked");
}

#[gpui_kit::test]
fn the_pointer_marks_and_unmarks_from_the_coverage_strip(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, BINARY);
    click_id(cx, handle, "proofread-mark-reviewed");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(BINARY)));
        assert_eq!(selected_row(window).as_deref(), Some(RENAMED));
    })
    .expect("marked by pointer");
    open_file(cx, handle, &reviewed(BINARY));
    click_id(cx, handle, "proofread-unmark-reviewed");
    cx.update_window(handle, |_, window, _| {
        assert!(!sees(window, &reviewed(BINARY)));
        assert_eq!(selected_row(window).as_deref(), Some(BINARY));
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
        let keys = label_of(window, "proofread-keys-hint").unwrap_or_default();
        assert!(
            keys.contains("r mark reviewed and go to the next file"),
            "{keys}"
        );
        assert!(keys.contains("u unmark"), "{keys}");
        let list = label_of(window, "proofread-files-hint").unwrap_or_default();
        assert!(
            list.contains("r mark reviewed and go to the next file"),
            "{list}"
        );
        let button = window.find("proofread-mark-reviewed");
        assert_eq!(
            button.label(),
            Some("Mark this file reviewed and go to the next file")
        );
    })
    .expect("the commands are named");
    // LIB is the last file: the diff holds the keyboard, the mark is made, the
    // list is not wrapped, and the reviewer is told.
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(LIB)));
        assert_eq!(selected_row(window).as_deref(), Some(&*reviewed(LIB)));
        let notice = label_of(window, "proofread-coverage-notice").unwrap_or_default();
        assert!(
            notice.contains("No file follows that is not reviewed")
                && notice.contains("2 earlier files are not reviewed yet")
                && notice.contains("does not wrap"),
            "{notice}"
        );
    })
    .expect("the end of the list is stated");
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
        let state = file_state(window).expect("the selected file says its state");
        assert!(
            state.starts_with("Reviewed by you, manually · 20") && state.ends_with(" UTC"),
            "{state}"
        );
        let labels = visible_labels(window);
        assert!(
            labels
                .iter()
                .any(|label| label.starts_with("Reviewed by you, manually · ")),
            "the row's lane says who: {labels:#?}"
        );
        // Not-yet-reviewed files say so in a symbol and in words.
        assert_eq!(
            labels
                .iter()
                .filter(|label| *label == "Not reviewed")
                .count(),
            2
        );
        // Nothing here says approval.
        for label in visible_labels(window) {
            let lower = label.to_lowercase();
            assert!(
                !lower.contains("approved") && !lower.contains("accepted"),
                "{label}"
            );
        }
        let label = label_of(window, "proofread-coverage-label").unwrap_or_default();
        assert!(label.contains("not approval"), "{label}");
    })
    .expect("attribution");
}

/// Write a private finding on the selected file with the keyboard.
fn write_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.update_window(handle, |_, window, cx| window.press("ctrl-alt-f", cx))
        .expect("open the editor");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input(words, cx);
        window.press("ctrl-enter", cx);
    })
    .expect("save");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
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
    for key in ["ctrl-alt-d", "escape", "ctrl-alt-m", "ctrl-alt-m"] {
        press(cx, handle, key);
    }
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 3 files reviewed"));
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
fn off_hides_coverage_keeps_every_mark_and_finding_and_collects_nothing(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, BINARY);
    open_file(cx, handle, LIB);
    write_finding(cx, handle, "Keep me.");
    let lib = "Modified: src/lib.rs, 1 private finding";
    let first_state = {
        open_file(cx, handle, &reviewed(BINARY));
        cx.update_window(handle, |_, window, _| file_state(window))
            .expect("state")
    };

    click_id(cx, handle, "proofread-coverage-off");
    cx.update_window(handle, |_, window, _| {
        assert!(total(window).is_none(), "no counter");
        assert!(window.try_find("proofread-mark-reviewed").is_none());
        assert!(window.try_find("proofread-unmark-reviewed").is_none());
        assert!(
            window
                .try_find("proofread-file-coverage/assets/logo.bin")
                .is_none(),
            "no row marks"
        );
        assert!(!sees(window, &reviewed(BINARY)));
        assert!(label_of(window, "proofread-coverage-off-note").is_some());
        let keys = label_of(window, "proofread-keys-hint").unwrap_or_default();
        assert!(
            !keys.contains("mark reviewed") && !keys.contains("unmark"),
            "{keys}"
        );
        let list = label_of(window, "proofread-files-hint").unwrap_or_default();
        assert!(!list.contains("mark reviewed"), "{list}");
    })
    .expect("off hides coverage");

    // The keys do nothing while it is off, wherever the keyboard is.
    open_file(cx, handle, lib);
    let before = cx
        .update_window(handle, |_, window, _| selected_row(window))
        .expect("row");
    press(cx, handle, "r");
    press(cx, handle, "u");
    press(cx, handle, "enter");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window), before, "r does not move on while off");
    })
    .expect("r does nothing");

    assert_eq!(data.drafts().len(), 1, "the finding is still on disk");
    assert_eq!(data.coverage_files().len(), 1, "and so is the mark");
    click_id(cx, handle, "proofread-coverage-manual");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 3 files reviewed (1 by you, manually)")
        );
        assert!(sees(window, &reviewed(BINARY)), "the earlier mark is back");
        assert!(
            sees_part(window, "Keep me."),
            "the finding was never touched"
        );
    })
    .expect("manual again");
    open_file(cx, handle, &reviewed(BINARY));
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            file_state(window),
            first_state,
            "who and when are as they were"
        );
    })
    .expect("attribution unchanged");
}

#[gpui_kit::test]
fn marks_and_the_mode_are_there_after_a_restart_and_the_mode_follows_the_reviewer(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    mark_row(cx, handle, BINARY);
    mark_row(cx, handle, RENAMED);
    assert_eq!(data.coverage_files().len(), 1);

    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut restarted, reopened, "main", "topic");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees(window, &reviewed(BINARY)));
            assert!(sees(window, &reviewed(RENAMED)));
            assert_eq!(
                total(window).as_deref(),
                Some("2 of 3 files reviewed (2 by you, manually)")
            );
        })
        .expect("the marks are restored");
    // Off, chosen here, applies to a different review of the same repository
    // after another restart.
    click_id(&mut restarted, reopened, "proofread-coverage-off");
    let mut third = restarted.new_app();
    let again = data.open(&mut third);
    settle_until(&mut third, again, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut third, again, "main", "extra");
    third
        .update_window(again, |_, window, _| {
            assert!(total(window).is_none(), "Off applies to another review too");
            assert!(label_of(window, "proofread-coverage-off-note").is_some());
        })
        .expect("mode survives");
    click_id(&mut third, again, "proofread-coverage-manual");
    third
        .update_window(again, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("0 of 1 file reviewed"),
                "a different review has its own marks"
            );
        })
        .expect("distinct reviews");
}

#[gpui_kit::test]
fn manual_is_the_default_when_nothing_was_chosen(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-coverage-manual").label(),
            Some("Coverage is Manual: you mark each file reviewed yourself")
        );
        assert_eq!(
            window.find("proofread-coverage-off").label(),
            Some("Switch coverage off")
        );
        assert_eq!(total(window).as_deref(), Some("0 of 3 files reviewed"));
    })
    .expect("manual");
}

/// Commit on `topic`, on top of what it has, with `lib` as the library file.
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
            ("moved.txt", b"same words\n"),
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

/// A restart: a fresh application context on the same data, reading `main`
/// against `topic` again.
fn reopen_topic(cx: &mut TestAppContext, data: &Data) -> (TestAppContext, AnyWindowHandle) {
    let mut restarted = cx.new_app();
    let handle = data.open(&mut restarted);
    settle_until(&mut restarted, handle, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut restarted, handle, "main", "topic");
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
    // The same files with the same contents in a new commit: only the commit
    // id differs.
    advance_topic(&fixture, "Reword only", LIB_AFTER);

    let (mut restarted, reopened) = reopen_topic(cx, &data);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("3 of 3 files reviewed (3 by you, manually)")
            );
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
                Some("2 of 3 files reviewed (2 by you, manually) · 1 needs another look")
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
    // The reviewer reads the new change and marks it: that is a fresh mark.
    open_file(&mut restarted, reopened, &earlier);
    press(&mut restarted, reopened, "r");
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("3 of 3 files reviewed (3 by you, manually)")
            );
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
            assert_eq!(total(window).as_deref(), Some("0 of 3 files reviewed"));
        })
        .expect("the other repository's review has no marks");
    assert_eq!(data.coverage_files().len(), 1);
}

#[gpui_kit::test]
fn a_mark_that_cannot_be_saved_says_so_and_is_not_shown_as_kept(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    // A file where the coverage directory must go: nothing can be written.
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
        assert_eq!(total(window).as_deref(), Some("0 of 3 files reviewed"));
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
        for id in [
            "proofread-coverage-manual",
            "proofread-coverage-off",
            "proofread-mark-reviewed",
        ] {
            let bounds = window.find(id).bounds();
            assert!(
                bounds.right() <= viewport.width && bounds.bottom() <= viewport.height,
                "{id} is inside the minimum window: {bounds:?}"
            );
        }
        tab_to(window, cx, "proofread-mark-reviewed");
        window.press("enter", cx);
    })
    .expect("reach the control with the keyboard");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 3 files reviewed (1 by you, manually)")
        );
    })
    .expect("the keyboard marked it");
}

/// Press Tab until the element `id` has the keyboard.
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
        window.press("ctrl-shift-p", cx);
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
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 1 file reviewed (1 by you, manually)")
        );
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
            assert_eq!(
                total(window).as_deref(),
                Some("1 of 1 file reviewed (1 by you, manually)")
            );
        })
        .expect("the pull request's marks");
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.method == "GET")
    );
}

// ---------------------------------------------------------------------------
// Automatic coverage: marking by navigating away after seeing a diff's end.
// ---------------------------------------------------------------------------

/// A file of `lines` numbered lines, every `every`-th of them edited when
/// `edited`, so one diff is as long as the file is.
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
    // Another review of the same target: it changes one file.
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

/// Open the auto fixture's review with Automatic chosen.
fn review_automatically(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture) {
    review_topic(cx, handle, fixture);
    click_id(cx, handle, "proofread-coverage-automatic");
    settle_frames(cx, handle);
}

/// Let what a frame paints and what it sets in motion land.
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

#[gpui_kit::test]
fn a_short_file_is_marked_automatically_when_the_reviewer_moves_on_without_scrolling(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A));
        assert_eq!(total(window).as_deref(), Some("0 of 7 files reviewed"));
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
            Some("1 of 7 files reviewed (1 automatically)")
        );
    })
    .expect("marked");
}

/// Scroll the diff of the selected file to its end, as a reviewer reading does.
fn read_to_the_end(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "escape");
    press(cx, handle, "enter");
    press(cx, handle, "end");
    settle_frames(cx, handle);
}

fn rule(window: &Window) -> Option<String> {
    label_of(window, "proofread-coverage-rule")
}

#[gpui_kit::test]
fn a_long_file_left_before_its_end_is_not_marked_and_one_read_to_the_end_is(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::new();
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
    // Reading part of it, then moving on, is not enough.
    press(cx, handle, "enter");
    press(cx, handle, "pagedown");
    press(cx, handle, "]");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(LONG_C));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
        assert!(!sees(window, &automatically(LONG_B)));
    })
    .expect("not marked");

    // Read all of the next one, scroll back up, and move on: marked.
    read_to_the_end(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(rule(window).as_deref(), Some("End shown: marks on leaving"));
    })
    .expect("the end was shown");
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
            Some("2 of 7 files reviewed (2 automatically)")
        );
    })
    .expect("marked on leaving");
}

#[gpui_kit::test]
fn a_file_passed_over_before_a_frame_drew_it_is_not_marked(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    // The first short file is on screen with its end. Down twice with no frame
    // between: the second short file is selected for an instant and never drawn.
    cx.update_window(handle, |_, window, cx| {
        for _ in 0..2 {
            window.dispatch_action(proofread::ShowNextFile.boxed_clone(), cx);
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
            Some("1 of 7 files reviewed (1 automatically)")
        );
    })
    .expect("only the drawn file counts");
}

#[gpui_kit::test]
fn files_without_a_displayed_diff_need_an_explicit_mark_which_stays_manual(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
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
    // Moving on from both marks neither.
    press(cx, handle, "up");
    press(cx, handle, "down");
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_F));
        assert!(
            total(window).as_deref().is_some_and(|total| {
                total.starts_with("0 of 7") || total.starts_with("1 of 7")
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
            file_state(window)
                .unwrap_or_default()
                .starts_with("Reviewed by you, manually"),
            "attributed to the reviewer: {:?}",
            file_state(window)
        );
    })
    .expect("explicit mark");
}

/// Every coverage file's text, for what was written to disk.
fn coverage_text(data: &Data) -> String {
    data.coverage_files()
        .iter()
        .map(|file| std::fs::read_to_string(file).expect("a coverage file"))
        .collect()
}

/// A way of moving off the first short file, which is on screen with its end.
struct Way {
    name: &'static str,
    /// Whether the way ends the reading of this comparison altogether.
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
                    window.press("ctrl-g", cx);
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
                click_id(cx, handle, "proofread-branch-mode/tip-to-tip");
                settle_until(cx, handle, |window, _| {
                    window.find("proofread-branch-mode/tip-to-tip").checked() == Some(true)
                });
                settle_frames(cx, handle);
            },
        },
        Way {
            leaves_the_review: true,
            name: "opening something else, which closes the review",
            go: |cx, handle| {
                click_id(cx, handle, "proofread-open-sample");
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
        let data = Data::new();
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
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    compare(cx, handle, "main", "extra");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("0 of 1 file reviewed"),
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
            Some("1 of 7 files reviewed (1 automatically)")
        );
    })
    .expect("the first review kept the mark made as it was left");
}

#[gpui_kit::test]
fn quitting_with_a_file_on_screen_marks_nothing_and_the_file_can_still_be_left_later(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    // The window goes away with the first short file's end on screen.
    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut restarted, reopened, "main", "topic");
    settle_frames(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(total(window).as_deref(), Some("0 of 7 files reviewed"));
            assert_eq!(
                window.find("proofread-coverage-automatic").label(),
                Some("Coverage is Automatic: moving on from a file whose end you saw marks it reviewed"),
                "the mode came back"
            );
        })
        .expect("nothing was marked by quitting");
    assert!(!coverage_text(&data).contains("automatic"));
    // Moving on in the new run is a navigation like any other.
    press(&mut restarted, reopened, "down");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees(window, &automatically(SHORT_A)));
        })
        .expect("marked in the new run");
}

#[gpui_kit::test]
fn an_automatic_mark_is_told_apart_and_unmarked_like_any_other_and_not_made_again_on_leaving(
    cx: &mut TestAppContext,
) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    press(cx, handle, "down");
    open_file(cx, handle, &automatically(SHORT_A));
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let state = file_state(window).unwrap_or_default();
        assert!(
            state.starts_with("Reviewed automatically, after its end was shown · 20")
                && state.ends_with(" UTC"),
            "{state}"
        );
        let lane = label_of_text(window, &state);
        assert!(lane, "the row's lane says the same in words");
        assert_eq!(
            window.find("proofread-unmark-reviewed").label(),
            Some("Unmark this file: it is no longer reviewed")
        );
    })
    .expect("attribution");

    // (Clicking back on the first file left the second, whose end was on
    // screen, so that one is marked too.)
    press(cx, handle, "u");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A));
        assert_eq!(rule(window).as_deref(), Some("Unmarked: not re-marked"));
    })
    .expect("unmarked");
    // Its end is still on screen, but the reviewer just said it is not
    // reviewed: leaving right away does not undo that.
    settle_frames(cx, handle);
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected_row(window).as_deref(),
            Some(&*automatically(SHORT_A2))
        );
        assert!(
            !sees(window, &automatically(SHORT_A)),
            "{:#?}",
            rows(window)
        );
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
    })
    .expect("not marked again");
    // A new visit that shows the end again is a new reading, and counts.
    press(cx, handle, "up");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 7 files reviewed (2 automatically)")
        );
    })
    .expect("a later visit marks it again");
}

fn label_of_text(window: &Window, state: &str) -> bool {
    window
        .find_all_by_role(Role::Label)
        .iter()
        .any(|element| element.label() == Some(state))
}

#[gpui_kit::test]
fn switching_modes_changes_only_what_is_marked_from_then_on(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);

    // Manual never marks by moving on, however much of a file was in view.
    open_file(cx, handle, SHORT_A2);
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(total(window).as_deref(), Some("0 of 7 files reviewed"));
        assert!(
            window.try_find("proofread-coverage-rule").is_none(),
            "Manual has no rule to tell"
        );
    })
    .expect("Manual marks nothing by moving on");

    // Manual -> Automatic: the earlier visit is not counted after the fact.
    click_id(cx, handle, "proofread-coverage-automatic");
    settle_frames(cx, handle);
    open_file(cx, handle, LONG_B);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
        assert!(sees(window, &automatically(SHORT_A2)));
        assert!(
            sees(window, SHORT_A),
            "the file seen under Manual is not marked"
        );
    })
    .expect("only the visit under Automatic counts");

    // Automatic -> Manual: the automatic mark and its source stay; no new ones.
    click_id(cx, handle, "proofread-coverage-manual");
    open_file(cx, handle, &automatically(SHORT_A2));
    open_file(cx, handle, SHORT_A);
    open_file(cx, handle, &automatically(SHORT_A2));
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
        assert!(sees(window, SHORT_A), "no new automatic mark under Manual");
        assert!(
            file_state(window)
                .unwrap_or_default()
                .starts_with("Reviewed automatically")
        );
    })
    .expect("Manual keeps what Automatic made");

    // Automatic -> Off: nothing shown, nothing collected, and what was in view
    // while Off is not held against the reviewer afterwards.
    click_id(cx, handle, "proofread-coverage-automatic");
    open_file(cx, handle, SHORT_A);
    settle_frames(cx, handle);
    click_id(cx, handle, "proofread-coverage-off");
    cx.update_window(handle, |_, window, _| {
        assert!(total(window).is_none(), "Off shows no counter");
        assert!(window.try_find("proofread-coverage-rule").is_none());
        assert!(label_of(window, "proofread-coverage-off-note").is_some());
    })
    .expect("Off hides");
    open_file(cx, handle, SHORT_A2);
    settle_frames(cx, handle);
    // Off -> Automatic: earlier marks are back exactly, and nothing new.
    click_id(cx, handle, "proofread-coverage-automatic");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
        assert!(sees(window, &automatically(SHORT_A2)));
        assert!(sees(window, SHORT_A), "seen while Off, never marked");
    })
    .expect("Off collected nothing");
    open_file(cx, handle, LONG_B);
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, SHORT_A));
    })
    .expect("and still nothing after moving on");
}

#[gpui_kit::test]
fn r_in_automatic_marks_by_the_reviewer_and_the_total_names_both_sources(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &reviewed(SHORT_A)), "{:#?}", rows(window));
        assert!(!sees(window, &automatically(SHORT_A)));
        assert_eq!(selected_row(window).as_deref(), Some(SHORT_A2));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 by you, manually)")
        );
    })
    .expect("a manual mark, whatever the end showed");
    settle_frames(cx, handle);
    press(cx, handle, "down");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("2 of 7 files reviewed (1 by you, manually · 1 automatically)")
        );
        assert!(
            sees(window, &reviewed(SHORT_A)),
            "the earlier mark keeps its source"
        );
    })
    .expect("both sources are counted and named");
}

#[gpui_kit::test]
fn reading_writing_and_opening_panels_never_mark_by_themselves(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    for key in ["enter", "?", "?", "escape"] {
        press(cx, handle, key);
    }
    write_finding(cx, handle, "A question about the short file.");
    for key in ["ctrl-alt-d", "escape"] {
        press(cx, handle, key);
    }
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected_row(window).as_deref(),
            Some(&*format!("{SHORT_A}, 1 private finding"))
        );
        assert_eq!(total(window).as_deref(), Some("0 of 7 files reviewed"));
        assert_eq!(rule(window).as_deref(), Some("End shown: marks on leaving"));
    })
    .expect("nothing was marked yet");
    assert!(data.coverage_files().is_empty());
    open_file(cx, handle, SHORT_A2);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 7 files reviewed (1 automatically)")
        );
    })
    .expect("only moving on marks");
}

#[gpui_kit::test]
fn automatic_marks_and_both_sources_are_there_after_a_restart(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    press(cx, handle, "down");
    press(cx, handle, "r");
    let before = cx
        .update_window(handle, |_, window, _| open_state(window))
        .expect("state");
    drop(before);
    open_file(cx, handle, &automatically(SHORT_A));
    let marked_at = cx
        .update_window(handle, |_, window, _| {
            file_state(window).unwrap_or_default()
        })
        .expect("when");

    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut restarted, reopened, "main", "topic");
    settle_frames(&mut restarted, reopened);
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(
                total(window).as_deref(),
                Some("2 of 7 files reviewed (1 by you, manually · 1 automatically)")
            );
            assert!(sees(window, &automatically(SHORT_A)), "{:#?}", rows(window));
            assert!(sees(window, &reviewed(SHORT_A2)));
        })
        .expect("both marks, with their sources");
    open_file(&mut restarted, reopened, &automatically(SHORT_A));
    restarted
        .update_window(reopened, |_, window, _| {
            assert_eq!(file_state(window).as_deref(), Some(marked_at.as_str()));
        })
        .expect("the time is as it was");
}

fn open_state(window: &Window) -> Option<String> {
    total(window)
}

#[gpui_kit::test]
fn ctrl_alt_m_turns_coverage_off_and_back_on_in_the_mode_it_had(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_automatically(cx, handle, &fixture);
    press(cx, handle, "ctrl-alt-m");
    cx.update_window(handle, |_, window, _| {
        assert!(total(window).is_none());
        assert!(label_of(window, "proofread-coverage-off-note").is_some());
    })
    .expect("off");
    press(cx, handle, "ctrl-alt-m");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-coverage-automatic").label(),
            Some(
                "Coverage is Automatic: moving on from a file whose end you saw marks it reviewed"
            )
        );
        let keys = label_of(window, "proofread-keys-hint").unwrap_or_default();
        assert!(keys.contains("Ctrl+Alt+M coverage on or off"), "{keys}");
    })
    .expect("back to automatic");
}

#[gpui_kit::test]
fn the_automatic_strip_keeps_the_diff_at_least_half_the_window(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
    );
    review_automatically(cx, handle, &fixture);
    for row in [SHORT_A, BIN_D] {
        open_file(cx, handle, row);
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let half = window.viewport_size().height / 2.;
            let body = window.find("diff-body").bounds();
            assert!(body.size.height >= half, "{row}: {body:?}");
            let strip = window.find("proofread-coverage-strip").bounds();
            assert!(
                strip.size.height <= gpui_kit::px(40.),
                "{row}: the strip stays one line: {strip:?}"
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
    let data = Data::new();
    let handle = data.open_with(pull_request_sources(&data, &github.url()), cx);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1104.), gpui_kit::px(900.)),
    );
    open_pull_request(cx, handle);
    click_id(cx, handle, "proofread-coverage-automatic");
    settle_frames(cx, handle);
    let opened = github.received().len();
    open_file(cx, handle, "Modified: src/main.rs");
    cx.update_window(handle, |_, window, _| {
        assert!(sees(window, &automatically(LIB)), "{:#?}", rows(window));
        assert_eq!(
            total(window).as_deref(),
            Some("1 of 2 files reviewed (1 automatically)")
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
                Some("2 of 2 files reviewed (1 by you, manually · 1 automatically)")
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

#[gpui_kit::test]
fn automatic_is_reachable_with_the_keyboard_at_the_smallest_window(cx: &mut TestAppContext) {
    let fixture = auto_fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let bounds = window.find("proofread-coverage-automatic").bounds();
        let viewport = window.viewport_size();
        assert!(
            bounds.right() <= viewport.width && bounds.bottom() <= viewport.height,
            "inside the minimum window: {bounds:?}"
        );
        tab_to(window, cx, "proofread-coverage-automatic");
        window.press("enter", cx);
    })
    .expect("choose Automatic by keyboard");
    settle_frames(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-coverage-automatic").label(),
            Some(
                "Coverage is Automatic: moving on from a file whose end you saw marks it reviewed"
            )
        );
    })
    .expect("chosen");
}
