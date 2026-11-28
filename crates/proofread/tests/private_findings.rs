//! UI integration tests: write a private finding about a line, a file, or the
//! whole comparison of a branch review.
//!
//! Every test drives the production Proofread window as a reviewer does, against
//! a real temporary repository and an application state directory of its own.
//! A restart is a second, freshly constructed window on the same state
//! directory. Assertions are about what the reviewer can see and reach, and
//! about what a fresh workspace shows afterwards - never widget nesting.

mod support;

use support::github::{GitHub, PrFile, PullRequest};

use std::path::{Path, PathBuf};

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, Window};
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
    main_tip: String,
    topic_tip: String,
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
    let topic = repository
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
    Fixture {
        dir,
        main_tip: root.to_string(),
        topic_tip: topic.to_string(),
    }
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

/// The finding editor's text field, when the editor is open.
fn finding_input(window: &Window) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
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

#[gpui_kit::test]
fn a_finding_on_a_line_is_written_from_the_keyboard_and_shown_at_that_line(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    cx.update_window(handle, |_, window, cx| {
        // From the list to the diff. The first press selects the first line
        // of the change, which is a changed line (line 3), not the context
        // above it; Shift+Down moves the selection to the line below it.
        window.press("enter", cx);
        window.press("ctrl-alt-l", cx);
        window.render_frame(cx);
        window.press("shift-down", cx);
        window.press("ctrl-alt-l", cx);
        window.render_frame(cx);
        assert!(finding_input(window).is_some(), "the finding editor opens");
        assert_eq!(
            label_of(window, "proofread-finding-editor-place").as_deref(),
            Some("About line 4 of src/lib.rs (modified side)")
        );
        assert_eq!(
            label_of(window, "proofread-finding-editor-line").as_deref(),
            Some("The line says: fn four() {}")
        );
        window.input("Why does this return a number?", cx);
        window.press("ctrl-enter", cx);
    })
    .expect("write the finding");

    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Private finding on line 4 of src/lib.rs (modified side): Why does this return a number?",
        )
    });
}

/// Write a finding from the keyboard: the command's key, the words, then
/// Ctrl+Enter. Each step is its own turn of the application, as a reviewer's
/// keystrokes are: a key's effects land once its handler has returned.
fn write_with_keys(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press the command's key");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(finding_input(window).is_some(), "{key} opens the editor");
        window.input(words, cx);
        window.press("ctrl-enter", cx);
    })
    .expect("write and save");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("the editor closes");
}

/// Press one key and let its effects land.
fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Press Tab until the element `id` has the keyboard, as a reviewer reaches a
/// control with no pointer. Fails if it is not reachable within a screenful.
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

#[gpui_kit::test]
fn a_saved_finding_is_there_when_a_fresh_workspace_opens_the_same_review(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "ctrl-alt-l");
    write_with_keys(
        cx,
        handle,
        "ctrl-alt-l",
        "Remember to ask about the return type",
    );
    settle_until(cx, handle, |window, _| {
        sees_part(window, "Remember to ask about the return type")
    });
    assert_eq!(data.drafts().len(), 1, "one draft file for the one review");
    let workspace = std::fs::read_to_string(data.dir.path().join("state").join("workspace.json"))
        .unwrap_or_default();
    assert!(
        !workspace.contains("Remember to ask"),
        "the draft is kept apart from the workspace's own state"
    );

    // A restart: a second application context on the same data directory.
    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut restarted, reopened, "main", "topic");
    open_file(
        &mut restarted,
        reopened,
        "Modified: src/lib.rs, 1 private finding",
    );
    settle_until(&mut restarted, reopened, |window, _| {
        sees(
            window,
            "Private finding on line 3 of src/lib.rs (modified side): Remember to ask about the return type",
        )
    });
    assert!(
        fixture.main_tip.len() == 40 && fixture.topic_tip.len() == 40,
        "the fixture's revisions are full ids"
    );
}

#[gpui_kit::test]
fn a_finding_can_be_written_on_a_file_with_no_text_diff(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);

    // A rename with no edits: its diff is empty, and so is a binary file's.
    for (row, path, words) in [
        (
            "Renamed from moved-from.txt, no content change: moved.txt",
            "moved.txt",
            "Is the rename deliberate?",
        ),
        (
            "Modified, binary file, no text diff: assets/logo.bin",
            "assets/logo.bin",
            "Who regenerated the logo?",
        ),
    ] {
        open_file(cx, handle, row);
        write_with_keys(cx, handle, "ctrl-alt-f", words);
        let card = format!("Private finding on file {path}: {words}");
        settle_until(cx, handle, |window, _| sees(window, &card));
    }

    cx.update_window(handle, |_, window, _| {
        let rows = visible_labels(window);
        assert!(
            rows.iter().any(|row| row
                == "Renamed from moved-from.txt, no content change: moved.txt, 1 private finding"),
            "the rename's row says it has a finding, in words: {rows:#?}"
        );
        assert!(
            rows.iter().any(|row| row
                == "Modified, binary file, no text diff: assets/logo.bin, 1 private finding"),
            "the binary file's row says it has a finding"
        );
        assert!(
            rows.iter()
                .all(|row| row != "Modified: src/lib.rs, 1 private finding"),
            "a file with no finding says nothing"
        );
    })
    .expect("rows");
}

#[gpui_kit::test]
fn a_finding_on_the_whole_comparison_lives_in_the_draft_panel(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);

    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-draft-panel").is_none(),
            "the draft is disclosed on demand, not in the default view"
        );
    })
    .expect("no draft panel by default");
    write_with_keys(cx, handle, "ctrl-alt-c", "Overall this is a clear change.");
    settle_until(cx, handle, |window, _| {
        window
            .find_all_by_label("Private draft, 1 private finding")
            .iter()
            .any(|button| button.visible())
    });

    press(cx, handle, "ctrl-alt-d");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-draft-panel").focused(),
            Some(true),
            "opening the draft moves the keyboard into it"
        );
        let heading = label_of(window, "proofread-draft-heading").expect("a heading");
        assert!(
            heading.contains("on this device only, not sent"),
            "the draft says it is private: {heading}"
        );
        assert!(sees_part(
            window,
            "the whole comparison: Overall this is a clear change."
        ));
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-draft-panel").is_none(),
            "Escape closes the draft"
        );
        assert_eq!(window.find("proofread-detail-pane").focused(), Some(true));
    })
    .expect("the draft panel");
}

#[gpui_kit::test]
fn each_kind_of_finding_is_edited_and_removed_from_the_keyboard(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    write_with_keys(cx, handle, "ctrl-alt-c", "comparison words");
    write_with_keys(cx, handle, "ctrl-alt-f", "file words");
    press(cx, handle, "enter");
    press(cx, handle, "ctrl-alt-l");
    write_with_keys(cx, handle, "ctrl-alt-l", "line words");
    press(cx, handle, "ctrl-alt-d");
    settle_until(cx, handle, |window, _| {
        sees_part(window, "line 3 of src/lib.rs (modified side): line words")
    });

    for (id, before, after) in [
        (
            "finding-1",
            "the whole comparison: comparison words",
            "the whole comparison: comparison reworded",
        ),
        (
            "finding-2",
            "file src/lib.rs: file words",
            "file src/lib.rs: file reworded",
        ),
        (
            "finding-3",
            "line 3 of src/lib.rs (modified side): line words",
            "line 3 of src/lib.rs (modified side): line reworded",
        ),
    ] {
        cx.update_window(handle, |_, window, cx| {
            assert!(sees_part(window, before), "{before}");
            tab_to(window, cx, &format!("proofread-draft-edit/{id}"));
            window.press("enter", cx);
        })
        .expect("choose Edit");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let input = finding_input(window).expect("Edit opens the editor");
            assert_eq!(input.focused(), Some(true), "the keyboard is in the text");
            window.press("ctrl-a", cx);
            window.input(after.rsplit(": ").next().unwrap(), cx);
            window.press("ctrl-enter", cx);
        })
        .expect("rewrite");
        cx.run_until_parked();
        settle_until(cx, handle, |window, _| sees_part(window, after));
        cx.update_window(handle, |_, window, _| {
            assert!(!sees_part(window, before), "the old words are gone");
        })
        .expect("edited");
    }

    for id in ["finding-3", "finding-2", "finding-1"] {
        cx.update_window(handle, |_, window, cx| {
            // Closing and opening the draft puts the keyboard in it again.
            window.press("ctrl-alt-d", cx);
            window.press("ctrl-alt-d", cx);
            tab_to(window, cx, &format!("proofread-draft-remove/{id}"));
            window.press("enter", cx);
        })
        .expect("remove");
        cx.run_until_parked();
        settle_until(cx, handle, |window, _| {
            window
                .try_find(format!("proofread-draft-row/{id}"))
                .is_none()
        });
    }
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-draft-empty").is_some());
        assert!(
            !sees_part(window, "Private finding on "),
            "no card is left in the diff or above it"
        );
        assert!(sees(window, "Private draft, 0 private findings"));
    })
    .expect("empty");
}

/// Click the element `id` and let the click's effects land.
fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| window.click(id.to_owned(), cx))
        .expect("click");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Click the first visible element named `label`, at its centre.
fn click_label(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
    cx.update_window(handle, |_, window, cx| {
        let element = window
            .find_all_by_label(label)
            .into_iter()
            .find(|element| element.visible())
            .unwrap_or_else(|| panic!("a visible element named {label}"));
        click_element(window, &element, cx);
    })
    .expect("click");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Type into the open finding editor, then click Save.
fn type_and_save(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str, replace: bool) {
    cx.update_window(handle, |_, window, cx| {
        assert!(finding_input(window).is_some(), "the editor is open");
        if replace {
            window.press("ctrl-a", cx);
        }
        window.input(words, cx);
    })
    .expect("type");
    click(cx, handle, "proofread-finding-save");
}

#[gpui_kit::test]
fn a_finding_on_a_line_is_written_edited_and_removed_with_the_pointer(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    click_label(cx, handle, "Select Modified line 3");
    click(cx, handle, "proofread-finding-write-line");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finding-editor-place").as_deref(),
            Some("About line 3 of src/lib.rs (modified side)")
        );
        assert_eq!(
            label_of(window, "proofread-finding-editor-line").as_deref(),
            Some("The line says: fn three() -> u8 { 3 }")
        );
    })
    .expect("the editor names the line");
    type_and_save(cx, handle, "Please justify the new signature.", false);
    let card = "Private finding on line 3 of src/lib.rs (modified side): Please justify the new signature.";
    settle_until(cx, handle, |window, _| sees(window, card));

    click(cx, handle, "proofread-finding-edit/finding-1");
    type_and_save(cx, handle, "Signature justified.", true);
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Private finding on line 3 of src/lib.rs (modified side): Signature justified.",
        ) && !sees(window, card)
    });

    click(cx, handle, "proofread-finding-remove/finding-1");
    settle_until(cx, handle, |window, _| {
        !sees_part(window, "Private finding on ")
    });
}

#[gpui_kit::test]
fn a_finding_can_be_written_on_the_original_side_of_a_line(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    // The diff's own add control sits beside each side's line; the original
    // side is the left one.
    cx.update_window(handle, |_, window, cx| {
        let mut adds: Vec<ElementSnapshot> = window
            .find_all_by_label("Add annotation to line 3")
            .into_iter()
            .collect();
        adds.sort_by(|a, b| {
            a.bounds()
                .center()
                .x
                .partial_cmp(&b.bounds().center().x)
                .expect("positions compare")
        });
        assert_eq!(adds.len(), 2, "one control for each side of the line");
        click_element(window, &adds[0], cx);
    })
    .expect("add on the original side");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-finding-editor-place").as_deref(),
            Some("About line 3 of src/lib.rs (original side)")
        );
        assert_eq!(
            label_of(window, "proofread-finding-editor-line").as_deref(),
            Some("The line says: fn three() {}")
        );
    })
    .expect("the editor names the original line");
    type_and_save(cx, handle, "What was wrong with the old one?", false);
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Private finding on line 3 of src/lib.rs (original side): What was wrong with the old one?",
        )
    });
}

#[gpui_kit::test]
fn findings_on_a_file_and_the_comparison_are_written_edited_and_removed_with_the_pointer(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    click(cx, handle, "proofread-finding-write-file");
    type_and_save(cx, handle, "File words", false);
    settle_until(cx, handle, |window, _| {
        sees(window, "Private finding on file src/lib.rs: File words")
    });
    click(cx, handle, "proofread-file-finding-edit/finding-1");
    type_and_save(cx, handle, "File reworded", true);
    settle_until(cx, handle, |window, _| {
        sees(window, "Private finding on file src/lib.rs: File reworded")
    });

    click(cx, handle, "proofread-finding-write-comparison");
    type_and_save(cx, handle, "Comparison words", false);
    click(cx, handle, "proofread-draft-toggle");
    settle_until(cx, handle, |window, _| {
        sees_part(window, "the whole comparison: Comparison words")
    });
    click(cx, handle, "proofread-draft-edit/finding-2");
    type_and_save(cx, handle, "Comparison reworded", true);
    settle_until(cx, handle, |window, _| {
        sees_part(window, "the whole comparison: Comparison reworded")
    });

    click(cx, handle, "proofread-draft-remove/finding-2");
    click(cx, handle, "proofread-file-finding-remove/finding-1");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-draft-empty").is_some()
            && !sees_part(window, "Private finding on ")
    });
}

#[gpui_kit::test]
fn a_finding_need_not_be_a_defect_and_records_what_it_was_written_against(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");

    press(cx, handle, "enter");
    press(cx, handle, "ctrl-alt-l");
    write_with_keys(cx, handle, "ctrl-alt-l", "Nice use of a default here.");
    press(cx, handle, "ctrl-alt-d");

    cx.update_window(handle, |_, window, _| {
        let labels = visible_labels(window);
        let row = labels
            .iter()
            .find(|label| {
                label.contains("Nice use of a default here.") && label.contains("Written against")
            })
            .expect("the observation is in the draft");
        // What it was written against: the pinned revisions, and the line as
        // it then read.
        let expected = format!(
            "Written against {} → {} · the line said: fn three() -> u8 {{ 3 }}",
            &fixture.main_tip[..7],
            &fixture.topic_tip[..7]
        );
        assert!(row.contains(&expected), "{row}");
        // Its words never call it a defect.
        for label in &labels {
            let lower = label.to_lowercase();
            assert!(
                !lower.contains("issue") && !lower.contains("bug"),
                "findings are not issues or bugs: {label}"
            );
        }
        assert!(
            label_of(window, "proofread-draft-heading")
                .expect("a heading")
                .contains("not sent"),
            "the draft says it is private and unsent"
        );
        // Writing it marked nothing: the file's row only says it has a finding.
        assert!(sees(window, "Modified: src/lib.rs, 1 private finding"));
        assert!(
            !labels.iter().any(|label| label.ends_with(", reviewed")),
            "writing a finding does not mark anything reviewed"
        );
        assert_eq!(
            label_of(window, "proofread-coverage-total").as_deref(),
            Some("0 of 3 files reviewed")
        );
    })
    .expect("the draft");
}

#[gpui_kit::test]
fn drafts_of_two_reviews_stay_apart_and_a_corrupt_draft_loses_nothing_else(
    cx: &mut TestAppContext,
) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    open_repository(cx, handle, &fixture);

    compare(cx, handle, "main", "topic");
    write_with_keys(cx, handle, "ctrl-alt-c", "About topic into main");
    // Another feature of the same target is another review.
    compare(cx, handle, "main", "extra");
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, "Private draft, 0 private findings"),
            "another review starts with a draft of its own"
        );
    })
    .expect("a fresh draft");
    write_with_keys(cx, handle, "ctrl-alt-c", "About main into extra");
    assert_eq!(data.drafts().len(), 2, "one saved draft for each review");

    // Back in the first review its own finding is there, and only that one.
    compare(cx, handle, "main", "topic");
    press(cx, handle, "ctrl-alt-d");
    cx.update_window(handle, |_, window, _| {
        assert!(sees_part(
            window,
            "the whole comparison: About topic into main"
        ));
        assert!(!sees_part(window, "About main into extra"));
    })
    .expect("the first review's draft");

    // One draft file is spoiled. A fresh workspace still opens, and the other
    // review keeps its finding.
    let spoiled = data
        .drafts()
        .into_iter()
        .find(|path| {
            std::fs::read_to_string(path)
                .map(|text| text.contains("About topic into main"))
                .unwrap_or(false)
        })
        .expect("the first review's draft file");
    std::fs::write(&spoiled, b"{ this is not a draft").expect("spoil the file");
    let mut restarted = cx.new_app();
    let reopened = data.open(&mut restarted);
    settle_until(&mut restarted, reopened, |window, _| {
        window.try_find("proofread-compare-branches").is_some()
    });
    compare(&mut restarted, reopened, "main", "topic");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(
                sees(window, "Private draft, 0 private findings"),
                "an unreadable draft is an empty one, not a failed workspace"
            );
        })
        .expect("an empty draft");
    write_with_keys(&mut restarted, reopened, "ctrl-alt-c", "Starting again");
    compare(&mut restarted, reopened, "main", "extra");
    press(&mut restarted, reopened, "ctrl-alt-d");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees_part(
                window,
                "the whole comparison: About main into extra"
            ));
        })
        .expect("the other review is untouched");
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

/// Open the pull request in `handle` and wait for its files.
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
fn private_findings_on_a_pull_request_never_reach_the_forge(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let data = Data::new();
    let handle = data.open_with(pull_request_sources(&data, &github.url()), cx);
    // Tall enough for the reading chrome and a finding card under its line.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1104.), gpui_kit::px(900.)),
    );
    open_pull_request(cx, handle);
    open_file(cx, handle, "Modified: src/lib.rs");
    let opened = github.received();
    assert!(!opened.is_empty(), "the pull request was read");
    assert!(
        opened.iter().all(|request| request.method == "GET"),
        "opening only reads"
    );

    write_with_keys(cx, handle, "ctrl-alt-c", "Overall: reads well.");
    write_with_keys(cx, handle, "ctrl-alt-f", "About the file as a whole.");
    press(cx, handle, "enter");
    press(cx, handle, "ctrl-alt-l");
    write_with_keys(cx, handle, "ctrl-alt-l", "About a line.");
    click(cx, handle, "proofread-file-finding-edit/finding-2");
    type_and_save(cx, handle, "About the file, reworded.", true);
    click(cx, handle, "proofread-finding-remove/finding-3");
    settle_until(cx, handle, |window, _| {
        sees(
            window,
            "Private finding on file src/lib.rs: About the file, reworded.",
        ) && !sees_part(window, "About a line.")
    });
    assert_eq!(
        github.received().len(),
        opened.len(),
        "writing, editing and removing findings made no request to the forge"
    );

    // The draft is this pull request's: a fresh window finds it again.
    assert_eq!(data.drafts().len(), 1);
    let mut restarted = cx.new_app();
    let reopened = data.open_with(pull_request_sources(&data, &github.url()), &mut restarted);
    open_pull_request(&mut restarted, reopened);
    press(&mut restarted, reopened, "ctrl-alt-d");
    restarted
        .update_window(reopened, |_, window, _| {
            assert!(sees_part(
                window,
                "the whole comparison: Overall: reads well."
            ));
            assert!(sees_part(
                window,
                "file src/lib.rs: About the file, reworded."
            ));
        })
        .expect("the pull request's draft");
}

#[gpui_kit::test]
fn the_draft_leads_to_each_finding_where_it_was_written(cx: &mut TestAppContext) {
    let fixture = fixture();
    let data = Data::new();
    let handle = data.open(cx);
    review_topic(cx, handle, &fixture);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "ctrl-alt-l");
    write_with_keys(cx, handle, "ctrl-alt-l", "A line of the library");
    open_file(
        cx,
        handle,
        "Renamed from moved-from.txt, no content change: moved.txt",
    );
    write_with_keys(cx, handle, "ctrl-alt-f", "About the rename");
    open_file(
        cx,
        handle,
        "Modified, binary file, no text diff: assets/logo.bin",
    );

    // From the keyboard: the draft, then the finding's own Show control.
    press(cx, handle, "ctrl-alt-d");
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-draft-go/finding-1");
        window.press("enter", cx);
    })
    .expect("show the line finding");
    settle_until(cx, handle, |window, _| {
        window
            .find_all_by_label("Modified: src/lib.rs, 1 private finding")
            .iter()
            .any(|row| row.selected() == Some(true))
            && sees(
                window,
                "Private finding on line 3 of src/lib.rs (modified side): A line of the library",
            )
    });

    // And with the pointer, for a finding about a file with no diff.
    click(cx, handle, "proofread-draft-go/finding-2");
    settle_until(cx, handle, |window, _| {
        window
            .find_all_by_label(
                "Renamed from moved-from.txt, no content change: moved.txt, 1 private finding",
            )
            .iter()
            .any(|row| row.selected() == Some(true))
            && sees(
                window,
                "Private finding on file moved.txt: About the rename",
            )
    });
}
