//! UI integration tests: write a private finding about a line, a file, or the
//! whole comparison of a branch review.
//!
//! Every test drives the production Proofread window as a reviewer does, against
//! a real temporary repository and an application state directory of its own.
//! A restart is a second, freshly constructed window on the same state
//! directory. Assertions are about what the reviewer can see and reach, and
//! about what a fresh workspace shows afterwards - never widget nesting.

mod support;

use std::path::Path;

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
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root_commit);
    drop(root_tree);
    drop(topic_tree);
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
        cx.update(proofread::init);
        let root = self.dir.path();
        let sources = ExtensionSources::at(root.join("plugins"), root.join("data"));
        let store = StateStore::at(root.join("state").join("workspace.json"));
        let (handle, _view) = cx
            .update(|cx| proofread::open_with_state(sources, Some(store), cx))
            .expect("open the production Proofread window");
        handle
    }

    /// Every draft file on this device.
    fn drafts(&self) -> Vec<std::path::PathBuf> {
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
    panic!("the workspace did not reach the expected state within 30 s");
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
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-compare-branches", cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-target/refs/heads/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-branch-target/refs/heads/main", cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-feature/refs/heads/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-branch-feature/refs/heads/topic", cx);
    })
    .expect("choose the feature");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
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
        // of the change; Shift+Down moves the selection to the line below it.
        window.press("enter", cx);
        window.press("ctrl-alt-l", cx);
        window.render_frame(cx);
        for _ in 0..3 {
            window.press("shift-down", cx);
        }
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
