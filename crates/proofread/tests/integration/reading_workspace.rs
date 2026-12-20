use crate::support::{self, painted};

use std::path::Path;

use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, Window, px, size,
};
use tempfile::TempDir;

const LONG_PATH: &str = "packages/workspace/crates/review-reader/src/presentation/aggregate_changes/\
     very_long_directory_name_for_reading_files/module_with_a_remarkably_long_descriptive_name.rs";

const GUIDE: &str = "guide one\nguide two\nguide three\nguide four\nguide five\nguide six\n";
const NOTES: &str = "note 1\nnote 2\nnote 3\nnote 4\nnote 5\nnote 6\nnote 7\nnote 8\n";
const NOTES_EDITED: &str =
    "note 1\nnote 2\nnote 3\nnote 4 edited\nnote 5\nnote 6\nnote 7\nnote 8\n";

/// ```text
/// root --- main  (checked out; adds target-only.txt)
///      \-- topic (modifies, adds, deletes, renames, changes a mode, ...)
/// ```
struct Kinds {
    dir: TempDir,
    topic_tip: git2::Oid,
}

fn entry(path: &str, id: git2::Oid, mode: u32) -> git2::IndexEntry {
    git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

/// `(path, bytes, mode)` entries as one tree.
fn tree<'repo>(
    repository: &'repo git2::Repository,
    entries: &[(&str, Vec<u8>, u32)],
) -> git2::Tree<'repo> {
    let mut index = git2::Index::new().expect("an in-memory index");
    for (path, bytes, mode) in entries {
        let id = repository.blob(bytes).expect("a blob");
        index.add(&entry(path, id, *mode)).expect("an entry");
    }
    let id = index.write_tree_to(repository).expect("a tree");
    repository.find_tree(id).expect("the tree")
}

fn kinds() -> Kinds {
    kinds_with_bulk(0)
}

/// The same history, and `bulk` more added files of forty lines each: enough
/// for the list and the diff to need their own scrolling.
fn kinds_with_bulk(bulk: usize) -> Kinds {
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
    let later = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520 + 3_600, 60),
    )
    .expect("a signature");

    let regular = 0o100_644;
    let executable = 0o100_755;
    let huge: Vec<u8> = "xxxxxxxxx\n".repeat(60_000).into_bytes();

    let mut root_files: Vec<(&str, Vec<u8>, u32)> = vec![
        ("src/lib.rs", b"fn one() {}\n".to_vec(), regular),
        ("old.txt", b"to be deleted\n".to_vec(), regular),
        ("guide.txt", GUIDE.as_bytes().to_vec(), regular),
        ("notes.txt", NOTES.as_bytes().to_vec(), regular),
        ("script.sh", b"#!/bin/sh\necho hi\n".to_vec(), regular),
        ("assets/logo.bin", vec![0, 1, 2, 3, 255], regular),
        ("big.txt", b"small\n".to_vec(), regular),
        (LONG_PATH, b"fn long() {}\n".to_vec(), regular),
    ];
    let root_tree = tree(&repository, &root_files);
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &later,
            &later,
            "Open the workspace",
            &root_tree,
            &[],
        )
        .expect("the root commit");
    let root_commit = repository.find_commit(root).expect("the root");

    let mut topic_files: Vec<(String, Vec<u8>, u32)> = vec![
        (
            "src/lib.rs".to_owned(),
            b"fn one() {}\nfn two() {}\n".to_vec(),
            regular,
        ),
        ("docs/added.md".to_owned(), b"# Added\n".to_vec(), regular),
        (
            "docs/guide.txt".to_owned(),
            GUIDE.as_bytes().to_vec(),
            regular,
        ),
        (
            "notes-final.txt".to_owned(),
            NOTES_EDITED.as_bytes().to_vec(),
            regular,
        ),
        (
            "script.sh".to_owned(),
            b"#!/bin/sh\necho hi\n".to_vec(),
            executable,
        ),
        (
            "assets/logo.bin".to_owned(),
            vec![0, 1, 2, 3, 4, 255],
            regular,
        ),
        ("big.txt".to_owned(), huge, regular),
        (
            LONG_PATH.to_owned(),
            b"fn long() {}\nfn longer() {}\n".to_vec(),
            regular,
        ),
    ];
    for index in 0..bulk {
        let lines: String = (0..40)
            .map(|line| format!("bulk {index} line {line}\n"))
            .collect();
        topic_files.push((
            format!("bulk/file-{index:02}.txt"),
            lines.into_bytes(),
            regular,
        ));
    }
    let topic_entries: Vec<(&str, Vec<u8>, u32)> = topic_files
        .iter()
        .map(|(path, bytes, mode)| (path.as_str(), bytes.clone(), *mode))
        .collect();
    let topic_tree = tree(&repository, &topic_entries);
    let topic_tip = repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            "Propose every kind of change",
            &topic_tree,
            &[&root_commit],
        )
        .expect("the topic commit");

    root_files.push(("target-only.txt", b"landed on main\n".to_vec(), regular));
    let main_tree = tree(&repository, &root_files);
    repository
        .commit(
            Some("refs/heads/main"),
            &later,
            &later,
            "Land unrelated work",
            &main_tree,
            &[&root_commit],
        )
        .expect("the main commit");
    // A branch to check out, and a working tree that matches `main`: a
    // checkout needs a clean checkout to start from.
    repository
        .branch("side", &root_commit, false)
        .expect("a branch to check out");
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root_commit);
    drop(root_tree);
    drop(topic_tree);
    drop(main_tree);
    Kinds { dir, topic_tip }
}

impl Kinds {
    fn path(&self) -> &Path {
        self.dir.path()
    }
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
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

fn label_of(window: &Window, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

/// A window tall enough to show every row of the fixture's file list at once:
/// the column carries its tabs, the name filter, the directory headings and the
/// footer besides the files.
fn tall(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.simulate_window_resize(handle, size(px(1366.), px(1400.)));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render the tall window");
}

fn file_rows(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .filter(|row| row.visible())
        .filter_map(|row| row.label().map(str::to_owned))
        .collect()
}

fn review_topic(cx: &mut TestAppContext, fixture: &Kinds) -> AnyWindowHandle {
    review_branches(cx, fixture, "main", "topic")
}

fn open_repository(cx: &mut TestAppContext, fixture: &Kinds) -> AnyWindowHandle {
    open_repository_until(cx, fixture, |window| {
        window.find_all_by_role(Role::ListItem).len() >= 2
    })
}

fn open_repository_until(
    cx: &mut TestAppContext,
    fixture: &Kinds,
    ready: impl Fn(&Window) -> bool,
) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window, _| {
        support::can_compare(window) && ready(window)
    });
    handle
}

fn review_branches(
    cx: &mut TestAppContext,
    fixture: &Kinds,
    target: &str,
    feature: &str,
) -> AnyWindowHandle {
    let handle = open_repository(cx, fixture);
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
    });
    handle
}

fn click_element(window: &mut Window, element: &ElementSnapshot, cx: &mut gpui_kit::App) {
    let center = element.bounds().center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

#[gpui_kit::test]
fn every_changed_file_is_listed_with_the_kind_of_change_it_is(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    tall(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let rows = file_rows(window);
        let expected = [
            "Modified: src/lib.rs",
            "Added: docs/added.md",
            "Deleted: old.txt",
            "Renamed from guide.txt, no content change: docs/guide.txt",
            "Renamed from notes.txt, content edited: notes-final.txt",
            "Mode changed 100644 → 100755 (now executable), content unchanged: script.sh",
            "Modified, binary file, no text diff: assets/logo.bin",
            "Modified, too large to load, no text diff: big.txt",
            &format!("Modified: {LONG_PATH}"),
        ];
        for label in expected {
            assert!(
                rows.iter().any(|row| row == label),
                "the file list names `{label}`; it lists {rows:#?}"
            );
        }
        assert!(
            rows.iter().all(|row| !row.contains("target-only")),
            "what the target gained is not a change of the feature"
        );
    })
    .expect("the file list");
}

fn choose_commits_tab(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::show_commits(window, cx);
        window.render_frame(cx);
    })
    .expect("choose the Commits tab");
}

#[gpui_kit::test]
fn a_branch_review_lists_commits_as_a_tab_with_its_count(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .find_all_by_label("Commits · 1")
                .iter()
                .any(|tab| tab.visible()),
            "the strip has Commits with the one commit the feature adds"
        );
        assert_eq!(
            label_of(window, "proofread-list-more").as_deref(),
            Some("More: plugin runs"),
            "Commits has left the more menu"
        );
    })
    .expect("the strip of a branch review");
}

#[gpui_kit::test]
fn the_selected_file_row_has_no_bar_beside_it_in_either_state(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        click_selected_row(window, cx);
        assert!(
            !selected_row_has_focus_bar(window),
            "the keyboard is the ring, not a bar down the row's edge"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(!selected_row_has_focus_bar(window));
    })
    .expect("look beside the selected row");
}

#[gpui_kit::test]
fn the_features_commits_are_a_tab_and_open_on_their_own(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    let commit_row = format!(
        "{} · Propose every kind of change · Ada Lovelace",
        &fixture.topic_tip.to_string()[..7]
    );

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-list-more").as_deref(),
            Some("More: plugin runs"),
            "the plugin runs are offered by name under more; the commits are a tab"
        );
        assert!(
            window.try_find("proofread-branch-commits-toggle").is_none(),
            "the band no longer carries a disclosure of its own"
        );
        assert!(
            window.try_find("proofread-branch-commits").is_none(),
            "the default view is the files and the diff, not the commits"
        );
    })
    .expect("the column offers Commits");

    choose_commits_tab(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window
                .find_all_by_label(&commit_row)
                .iter()
                .any(|row| row.visible()),
            "the feature's own commit is listed in the column"
        );
        assert!(
            window
                .find_all_by_label("Files · 9")
                .iter()
                .all(|tab| tab.selected() != Some(true)),
            "no tab of the strip is selected while Commits is open"
        );

        window.press("ctrl-shift-h", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-branch-commits").is_none(),
            "the same command from the keyboard shows the files again"
        );
        window.press("ctrl-shift-h", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-branch-commits").is_some());

        let row = window
            .find_all_by_label(&commit_row)
            .into_iter()
            .find(|row| row.visible())
            .expect("the commit row");
        click_element(window, &row, cx);
    })
    .expect("open the commits");

    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
            && label_of(window, "proofread-commit-subject").as_deref()
                == Some("Propose every kind of change")
    });
}

fn file_position(window: &Window) -> String {
    label_of(window, "proofread-file-indicator").unwrap_or_default()
}

fn click_selected_row(window: &mut Window, cx: &mut gpui_kit::App) {
    window.render_frame(cx);
    let row = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .find(|row| row.selected() == Some(true) && row.visible())
        .expect("a selected row");
    click_element(window, &row, cx);
    window.render_frame(cx);
}

fn selected_row(window: &Window) -> Option<String> {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .find(|row| row.selected() == Some(true) && row.visible())
        .and_then(|row| row.label().map(str::to_owned))
        .filter(|label| label.contains(": "))
}

#[gpui_kit::test]
fn a_branch_is_read_file_by_file_and_back_without_a_pointer(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    tall(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        let order: Vec<String> = file_rows(window)
            .into_iter()
            .filter(|label| label.contains(": "))
            .collect();
        assert_eq!(order.len(), 9);

        click_selected_row(window, cx);
        assert!(
            !window.find_all_by_label("Files · 9").is_empty(),
            "the Files tab says what it lists and how many"
        );
        assert_eq!(file_position(window), "File 1 of 9");
        assert_eq!(selected_row(window).as_deref(), Some(order[0].as_str()));

        window.press("down", cx);
        assert_eq!(file_position(window), "File 2 of 9");
        assert_eq!(
            selected_row(window).as_deref(),
            Some(order[1].as_str()),
            "the arrow keys move the selection through the files"
        );
        window.press("end", cx);
        assert_eq!(file_position(window), "File 9 of 9");
        assert_eq!(selected_row(window).as_deref(), Some(order[8].as_str()));
        window.press("home", cx);
        assert_eq!(file_position(window), "File 1 of 9");
        window.press("down", cx);
        window.press("up", cx);
        assert_eq!(file_position(window), "File 1 of 9");

        window.press("down", cx);
        window.press("enter", cx);
        assert_eq!(window.find("proofread-main-area").focused(), Some(true));
        assert_eq!(window.find("proofread-list-column").focused(), Some(false));
        window.press("]", cx);
        assert_eq!(file_position(window), "File 3 of 9");
        window.press("escape", cx);
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "Escape returns to the file list"
        );
        assert_eq!(
            selected_row(window).as_deref(),
            Some(order[2].as_str()),
            "the file the diff moved to is the one selected in the list"
        );
        window.press("]", cx);
        assert_eq!(
            file_position(window),
            "File 4 of 9",
            "the file commands work from the list as well"
        );
    })
    .expect("read the branch from the keyboard");
}

fn assert_chrome_reachable(window: &Window, controls: &[&'static str]) {
    let viewport = window.viewport_size();
    for id in controls {
        let control = window.find(*id);
        let bounds = control.bounds();
        assert!(control.visible(), "{id} is visible");
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= viewport.width + px(1.),
            "{id} lies inside the window: {bounds:?} in {viewport:?}"
        );
        assert!(
            bounds.size.width >= px(19.5) && bounds.size.height >= px(19.5),
            "{id} is big enough to hit: {bounds:?}"
        );
    }
}

const CHROME: [&str; 1] = ["proofread-commands"];

#[gpui_kit::test]
fn at_the_minimum_window_and_zoom_the_diff_keeps_the_window_and_every_control_is_reachable(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);

    for base_font in [16., 20.] {
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(base_font))
        });
        let minimum = cx.update(|cx| proofread::min_window_size(cx));
        cx.simulate_window_resize(handle, minimum);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let viewport = window.viewport_size();
            let diff = window.find("proofread-main-area").bounds();
            let sidebar = window
                .try_find("proofread-sidebar")
                .map_or(px(0.), |sidebar| sidebar.bounds().size.width);
            assert!(
                diff.size.width >= viewport.width - sidebar - px(2.),
                "at {base_font}px the diff keeps the whole window the sidebar leaves: {diff:?} beside {sidebar:?} in {viewport:?}"
            );
            assert!(
                window.try_find("proofread-list-column").is_none(),
                "the list does not take a column the diff needs"
            );
            assert_chrome_reachable(window, &CHROME);
            assert_chrome_reachable(
                window,
                &[
                    "proofread-row-lists",
                    "proofread-list-more",
                    "proofread-diff-view-menu",
                    "proofread-write-finding",
                    "proofread-finish-review",
                ],
            );
            let region = window.find("proofread-comparison-region").bounds();
            assert!(
                region.size.height >= gpui_kit::rems(8.).to_pixels(window.rem_size()),
                "at {base_font}px the diff keeps at least 8rem of height: {region:?}"
            );
        })
        .expect("the minimum window");
    }

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-commands", cx);
        window.render_frame(cx);
        window.input("compare branches", cx);
        window.render_frame(cx);
    })
    .expect("open the commands");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-command/compare-branches")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-command/compare-branches", cx);
        window.render_frame(cx);
    })
    .expect("choose Compare branches");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-target/refs/heads/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-branch-target/refs/heads/main")
                .is_some(),
            "Compare branches opens its picker at the minimum window and zoom"
        );
    })
    .expect("the minimum window");
}

#[gpui_kit::test]
fn a_narrow_window_reaches_any_file_by_name_from_the_keyboard_or_the_pointer(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-list-column").is_none());
        support::focus_main_area(window, cx);
        assert_eq!(window.find("proofread-main-area").focused(), Some(true));

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window).is_some(),
            "Escape reaches the files where the list has no column"
        );
        assert_eq!(
            support::picker_input(window).and_then(|input| input.focused()),
            Some(true),
            "the keyboard is in the picker's search field"
        );
        window.input("renamed-away", cx);
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-picker-empty").as_deref(),
            Some("No changed file matches."),
            "a search that finds nothing says so"
        );
    })
    .expect("the file picker");
    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .expect("leave the picker");
    settle_until(cx, handle, |window, _| {
        support::picker_input(window).is_none()
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-g", cx);
        window.render_frame(cx);
        window.input("guide", cx);
        window.render_frame(cx);
        let choices = window.find_all_by_role(Role::Button);
        assert!(
            choices.iter().any(|row| row.visible()
                && row.label()
                    == Some("Renamed from guide.txt, no content change: docs/guide.txt")),
            "the search matches the new path and the one it came from"
        );
        window.press("enter", cx);
    })
    .expect("choose the renamed file");
    settle_until(cx, handle, |window, _| {
        support::picker_input(window).is_none()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-main-area").focused(),
            Some(true),
            "the keyboard stays with the diff the file was opened in"
        );
        assert_eq!(
            label_of(window, "proofread-file-banner/docs/guide.txt").as_deref(),
            Some("Renamed from guide.txt, no content change: docs/guide.txt"),
            "the diff says which file it is showing and what kind of change it is"
        );
    })
    .expect("the chosen file");
}

fn select_row(window: &mut Window, label: &str, cx: &mut gpui_kit::App) {
    window.render_frame(cx);
    let row = window
        .find_all_by_label(label)
        .into_iter()
        .find(|row| row.visible() && row.role() == Some(Role::ListItem))
        .unwrap_or_else(|| panic!("a visible row labelled `{label}`"));
    click_element(window, &row, cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn a_file_with_no_text_diff_never_looks_unchanged_or_empty(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    tall(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        select_row(
            window,
            "Renamed from guide.txt, no content change: docs/guide.txt",
            cx,
        );
        assert_eq!(
            label_of(window, "proofread-file-banner/docs/guide.txt").as_deref(),
            Some("Renamed from guide.txt, no content change: docs/guide.txt"),
            "a rename without edits says it is a rename, not an empty diff"
        );
        assert!(
            window
                .try_find("proofread-no-text-diff/docs/guide.txt")
                .is_none(),
            "a rename is a text change: nothing claims the diff is missing"
        );

        select_row(
            window,
            "Mode changed 100644 → 100755 (now executable), content unchanged: script.sh",
            cx,
        );
        assert_eq!(
            label_of(window, "proofread-file-banner/script.sh").as_deref(),
            Some("Mode changed 100644 → 100755 (now executable), content unchanged: script.sh")
        );

        select_row(
            window,
            "Modified, binary file, no text diff: assets/logo.bin",
            cx,
        );
        let reason = label_of(window, "proofread-no-text-diff/assets/logo.bin")
            .expect("the reason is stated");
        assert!(
            reason.contains("binary file")
                && reason.contains("no text diff")
                && reason.contains("did change"),
            "the detail says why there is nothing to read as text: {reason}"
        );
        assert_eq!(
            label_of(window, "proofread-file-banner/assets/logo.bin").as_deref(),
            Some("Modified, binary file, no text diff: assets/logo.bin")
        );

        select_row(
            window,
            "Modified, too large to load, no text diff: big.txt",
            cx,
        );
        let reason =
            label_of(window, "proofread-no-text-diff/big.txt").expect("the reason is stated");
        assert!(
            reason.contains("too large to load") && reason.contains("600000 bytes"),
            "an oversized file says so and how big it is: {reason}"
        );

        select_row(window, "Modified: src/lib.rs", cx);
        assert!(
            window
                .try_find("proofread-file-banner/src/lib.rs")
                .is_none()
                && window
                    .try_find("proofread-no-text-diff/src/lib.rs")
                    .is_none(),
            "an ordinary text edit speaks through its diff"
        );
    })
    .expect("read the files with no text diff");
}

#[gpui_kit::test]
fn a_long_path_cannot_crowd_out_the_diff_and_the_list_and_diff_scroll_apart(
    cx: &mut TestAppContext,
) {
    let fixture = kinds_with_bulk(30);
    let handle = review_topic(cx, &fixture);
    let laptop = size(px(1280.), px(720.));
    cx.simulate_window_resize(handle, laptop);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let rem = window.rem_size();
        let list = window.find("proofread-list-column").bounds();
        let diff = window.find("proofread-main-area").bounds();
        assert!(
            diff.size.width >= px(36.) * rem.as_f32() / 16.,
            "the diff keeps at least 36rem at laptop width: {diff:?}"
        );
        assert!(
            diff.size.width > list.size.width,
            "surplus width goes to the diff: {diff:?} against {list:?}"
        );

        window.press("ctrl-g", cx);
        window.render_frame(cx);
        window.input("remarkably", cx);
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .expect("choose the long path from the picker");
    settle_until(cx, handle, |window, _| {
        support::picker_input(window).is_none()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let rem = window.rem_size();
        let list = window.find("proofread-list-column").bounds();
        let diff = window.find("proofread-main-area").bounds();
        let long_label = format!("Modified: {LONG_PATH}");
        let row = window
            .find_all_by_label(&long_label)
            .into_iter()
            .find(|row| row.role() == Some(Role::ListItem))
            .expect("the long path's row");
        assert!(
            row.bounds().right() <= list.right() && row.bounds().left() >= list.left(),
            "the long path stays inside the list: {:?} in {list:?}",
            row.bounds()
        );
        assert!(
            row.bounds().size.height <= rem * 3.,
            "the row does not grow to hold the path: {:?}",
            row.bounds()
        );
        assert_eq!(
            window.find("proofread-main-area").bounds().size.width,
            diff.size.width,
            "the path does not move the divider"
        );
        assert!(
            window.find("proofread-main-area").bounds().right() <= window.viewport_size().width
        );
    })
    .expect("the laptop window");

    let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
    // The cut-off is measured with the sidebar beside the list, as a reviewer
    // who keeps it shown has it; a review collapses it by default.
    cx.update_window(handle, |_, window, cx| window.press("ctrl-b", cx))
        .expect("show the sidebar");
    for base_font in [16., 20., 24.] {
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(base_font))
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let diff = window.find("proofread-main-area").bounds();
            let sidebar = window.find("proofread-sidebar").bounds().size.width;
            let room = window.viewport_size().width - sidebar;
            let fits = room.as_f32() >= base_font * (15. + 36.) + 1.;
            let gives_way = room.as_f32() <= base_font * (15. + 36.) - 1.;
            assert!(fits || gives_way, "the zooms are away from the cut-off");
            assert_eq!(
                window.try_find("proofread-list-column").is_some(),
                fits,
                "at {base_font}px the list is {}: {room:?} of room",
                if fits { "kept" } else { "given up" }
            );
            assert!(
                diff.size.width >= px(36. * base_font) || !fits,
                "at {base_font}px the diff keeps 36rem beside the list: {diff:?}"
            );
            assert!(
                diff.size.width >= room - px(2.) || fits,
                "at {base_font}px the diff takes all the room the sidebar leaves: {diff:?}"
            );
        })
        .expect("the zoomed laptop window");
    }
    cx.update(|cx| gpui_kit::component::Theme::update(cx, |theme| theme.font_size = default_font));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("restore the zoom");

    cx.update_window(handle, |_, window, cx| {
        select_row_first(window, cx);
    })
    .expect("choose the first bulk file");
    settle_until(cx, handle, |window, _| {
        support::picker_input(window).is_none()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let first_row = file_row_top(window, 0);
        let header = diff_header_top(window, "bulk/file-00.txt");
        window.scroll(
            "proofread-files-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-400.))),
            cx,
        );
        window.render_frame(cx);
        assert_ne!(file_row_top(window, 0), first_row, "the list scrolled");
        assert_eq!(
            diff_header_top(window, "bulk/file-00.txt"),
            header,
            "the diff did not move with the list"
        );
        assert!(
            file_position(window).ends_with(" of 39"),
            "the selection did not change"
        );
    })
    .expect("scroll the list");

    cx.update_window(handle, |_, window, cx| {
        let list_top = file_row_top(window, 0);
        let header = diff_header_top(window, "bulk/file-00.txt");
        window.scroll(
            "proofread-comparison-region",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-300.))),
            cx,
        );
        window.render_frame(cx);
        assert_ne!(
            try_diff_header_top(window, "bulk/file-00.txt"),
            Some(header),
            "the diff scrolled: its header moved or left the viewport"
        );
        assert_eq!(
            file_row_top(window, 0),
            list_top,
            "the list did not move with the diff"
        );
    })
    .expect("scroll the diff");
}

fn select_row_first(window: &mut Window, cx: &mut gpui_kit::App) {
    window.press("ctrl-g", cx);
    window.render_frame(cx);
    window.input("bulk/file-00", cx);
    window.render_frame(cx);
    window.press("enter", cx);
}

fn file_row_top(window: &Window, index: usize) -> gpui_kit::Pixels {
    let rows: Vec<ElementSnapshot> = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|row| row.label().is_some_and(|label| label.contains(": ")))
        .collect();
    rows.get(index).expect("a file row").bounds().top()
}

fn try_diff_header_top(window: &Window, path: &str) -> Option<gpui_kit::Pixels> {
    window
        .find_all_by_label(&format!("Collapse {path}"))
        .into_iter()
        .find(|header| !support::in_pinned_header(header.path()))
        .map(|header| header.bounds().top())
}

fn diff_header_top(window: &Window, path: &str) -> gpui_kit::Pixels {
    try_diff_header_top(window, path).unwrap_or_else(|| panic!("the diff has a header for {path}"))
}

mod pull_request_reading {
    use super::*;
    use proofread_extensions::ExtensionSources;
    use proofread_github_standin::{GitHub, PrFile, PullRequest};

    const URL: &str = "https://github.com/octo/proofread/pull/12";
    const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
    const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
    const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";

    pub fn pull_request() -> PullRequest {
        PullRequest {
            owner: "octo",
            repo: "proofread",
            number: 12,
            title: "Rename the reader",
            body: Some("Moves the reader and edits its handbook."),
            base_ref: "main",
            base_sha: BASE_SHA,
            head_ref: "reader",
            head_sha: HEAD_SHA,
            merge_base_sha: MERGE_BASE_SHA,
            files: vec![
                PrFile {
                    path: "src/lib.rs",
                    previous: None,
                    status: "modified",
                    old: Some("fn one() {}\n"),
                    new: Some("fn one() {}\nfn two() {}\n"),
                },
                PrFile {
                    path: "src/new.rs",
                    previous: Some("src/old.rs"),
                    status: "renamed",
                    old: Some("fn same() {}\n"),
                    new: Some("fn same() {}\n"),
                },
                PrFile {
                    path: "docs/handbook.md",
                    previous: Some("docs/guide.md"),
                    status: "renamed",
                    old: Some("# Guide\n\nOld words.\n"),
                    new: Some("# Guide\n\nNew words.\n"),
                },
                PrFile {
                    path: "docs/notes.md",
                    previous: None,
                    status: "added",
                    old: None,
                    new: Some("# Notes\n"),
                },
            ],
        }
    }

    pub fn open(cx: &mut TestAppContext, github: &GitHub) -> (AnyWindowHandle, TempDir) {
        let directory = TempDir::new().expect("a temporary directory");
        let root = directory.path();
        let sources = ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"))
            .with_forge_api_base("github", github.url());
        cx.update(proofread::init);
        let (handle, _view) = support::open_app(cx, support::Entry::Sources(sources));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("ctrl-shift-p", cx);
            window.render_frame(cx);
            window.input(URL, cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .expect("open the pull request");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-file-indicator").is_some()
        });
        (handle, directory)
    }
}

#[gpui_kit::test]
fn a_pull_request_is_read_through_the_same_file_list_and_shows_its_renames(
    cx: &mut TestAppContext,
) {
    let github = proofread_github_standin::GitHub::serving([pull_request_reading::pull_request()]);
    let (handle, _directory) = pull_request_reading::open(cx, &github);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.find_all_by_label("Files · 4").is_empty(),
            "the same navigator serves a pull request"
        );
        let rows = file_rows(window);
        for expected in [
            "Modified: src/lib.rs",
            "Added: docs/notes.md",
            "Renamed from src/old.rs, no content change: src/new.rs",
            "Renamed from docs/guide.md, content edited: docs/handbook.md",
        ] {
            assert!(
                rows.iter().any(|row| row == expected),
                "the pull request's list names `{expected}`; it lists {rows:#?}"
            );
        }
        assert!(
            window.try_find("proofread-review-detail").is_some(),
            "the pinned head stays visible while reading"
        );
        assert!(
            window.try_find("proofread-review-description").is_none(),
            "the description is within reach, not in the way"
        );

        select_row(
            window,
            "Renamed from src/old.rs, no content change: src/new.rs",
            cx,
        );
        assert_eq!(
            label_of(window, "proofread-file-banner/src/new.rs").as_deref(),
            Some("Renamed from src/old.rs, no content change: src/new.rs"),
            "a rename is not shown as an empty diff, nor as a plain modification"
        );
        window.press("down", cx);
        assert!(file_position(window).starts_with("File "));
        window.press("escape", cx);
    })
    .expect("read the pull request");

    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-list-column").is_none());
        window.click("proofread-commands", cx);
        window.render_frame(cx);
        window.input("review pull request", cx);
        window.render_frame(cx);
    })
    .expect("open the commands");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-command/review-pull-request")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-command/review-pull-request", cx);
        window.render_frame(cx);
    })
    .expect("choose Open pull request");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-pull-request-open").is_some()
    });
}

#[gpui_kit::test]
fn a_checkout_finishing_during_a_branch_review_leaves_the_review_where_it_was(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    // The checkout's branch is named in the sidebar, which a review collapses.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-b", cx);
    })
    .expect("show the sidebar");

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-g", cx);
        window.render_frame(cx);
        window.input("notes-final", cx);
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .expect("choose a file");
    settle_until(cx, handle, |window, _| {
        support::picker_input(window).is_none()
            && label_of(window, "proofread-file-banner/notes-final.txt").is_some()
    });
    let reading = |window: &Window| {
        (
            label_of(window, "proofread-file-banner/notes-final.txt"),
            selected_row(window),
            file_position(window),
            support::pinned_side(window, "Target"),
            support::pinned_side(window, "Feature"),
            label_of(window, "proofread-branch-merge-base"),
            label_of(window, "proofread-comparison-target"),
        )
    };
    let before = cx
        .update_window(handle, |_, window, _| reading(window))
        .expect("what is being read");
    assert_eq!(
        before.0.as_deref(),
        Some("Renamed from notes.txt, content edited: notes-final.txt")
    );

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Check out branch");
        window.render_frame(cx);
    })
    .expect("open the checkout picker");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-checkout/refs/heads/side")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-checkout/refs/heads/side", cx);
    })
    .expect("choose the branch to check out");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-repository-head").as_deref() == Some("checked out branch side")
            && window.try_find("proofread-checkout-busy").is_none()
            && label_of(window, "proofread-file-banner/notes-final.txt").is_some()
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            reading(window),
            before,
            "the same pinned revisions, the same file and the same position"
        );
        assert!(window.try_find("proofread-branch-title").is_some());
        assert!(
            window.try_find("proofread-detail-error").is_none()
                && window.try_find("proofread-files-unavailable").is_none(),
            "the review is shown, not an error"
        );
    })
    .expect("the review after the checkout");

    let repository = git2::Repository::open(fixture.path()).expect("the repository");
    assert_eq!(
        repository.head().expect("HEAD").name().expect("a name"),
        "refs/heads/side",
        "the checkout really happened"
    );
}

#[gpui_kit::test]
fn narrowing_the_window_does_not_strand_the_keyboard_on_the_list_that_left(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        support::focus_list_column(window, cx);
        assert_eq!(window.find("proofread-list-column").focused(), Some(true));
    })
    .expect("focus the list");

    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-list-column").is_none());
        assert_eq!(
            window.find("proofread-main-area").focused(),
            Some(true),
            "the keyboard moved to the diff with the list's column"
        );
        window.press("ctrl-g", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window).is_some(),
            "Go to file opens from the keyboard in the narrowed window"
        );
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .expect("the narrowed window");
    settle_until(cx, handle, |window, _| {
        support::picker_input(window).is_none()
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-commands", cx);
        window.render_frame(cx);
        window.input("compare branches", cx);
        window.render_frame(cx);
        window.click("proofread-command/compare-branches", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-picker").is_some(),
            "Compare opens after another picker was dismissed"
        );
    })
    .expect("reopen a picker");
}

/// The value a reviewer needs sits at the far end of a line much wider than
/// either half of a side-by-side diff at laptop width.
const LONG_LINE: &str = "    let policy = Policy { endpoint: endpoint.to_string(), timeout_secs: 30, \
     backoff_millis: 250, jitter_millis: 40, user_agent: \"proofread-reader-gate\", max_attempts: 7 };";

fn client_base() -> String {
    (1..=40).map(|line| format!("line {line}\n")).collect()
}

/// The client file after the feature: three separate edits (lines 3 and 6 in
/// one hunk, the long line in another), and nothing else.
fn client_edited() -> String {
    (1..=40)
        .map(|line| match line {
            3 => "line 3 edited\n".to_owned(),
            6 => "line 6 edited\n".to_owned(),
            20 => format!("{LONG_LINE}\n"),
            other => format!("line {other}\n"),
        })
        .collect()
}

/// A repository like a reviewer's own: `feature/retry-policy` is checked out,
/// `main` is the default branch and sorts after it, and the feature carries a
/// file with several separate edits, a second text file, a binary file and a
/// mode-only change.
fn reader_repo() -> Kinds {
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
    let regular = 0o100_644;
    let executable = 0o100_755;
    let base: Vec<(&str, Vec<u8>, u32)> = vec![
        ("src/client.rs", client_base().into_bytes(), regular),
        ("src/server.rs", b"alpha\nbeta\ngamma\n".to_vec(), regular),
        ("assets/logo.bin", vec![0, 1, 2, 3, 255], regular),
        (
            "scripts/build.sh",
            b"#!/bin/sh\necho build\n".to_vec(),
            regular,
        ),
        ("docs/guide.md", b"guide\n".to_vec(), regular),
    ];
    let base_tree = tree(&repository, &base);
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Open the workspace",
            &base_tree,
            &[],
        )
        .expect("the root commit");
    let root_commit = repository.find_commit(root).expect("the root");
    let feature: Vec<(&str, Vec<u8>, u32)> = vec![
        ("src/client.rs", client_edited().into_bytes(), regular),
        ("src/server.rs", b"alpha\nBETA\ngamma\n".to_vec(), regular),
        ("assets/logo.bin", vec![0, 1, 2, 3, 4, 255], regular),
        (
            "scripts/build.sh",
            b"#!/bin/sh\necho build\n".to_vec(),
            executable,
        ),
        ("docs/handbook.md", b"guide\n".to_vec(), regular),
        // Long enough that the whole diff does not fit one screen.
        (
            "zz/bulk.txt",
            (1..=120)
                .map(|line| format!("bulk {line}\n"))
                .collect::<String>()
                .into_bytes(),
            regular,
        ),
    ];
    let feature_tree = tree(&repository, &feature);
    let tip = repository
        .commit(
            Some("refs/heads/feature/retry-policy"),
            &signature,
            &signature,
            "Retry sends",
            &feature_tree,
            &[&root_commit],
        )
        .expect("the feature commit");
    let mut main_files = base.clone();
    main_files.push(("target-only.txt", b"landed on main\n".to_vec(), regular));
    let main_tree = tree(&repository, &main_files);
    repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Land unrelated work",
            &main_tree,
            &[&root_commit],
        )
        .expect("the main commit");
    repository
        .set_head("refs/heads/feature/retry-policy")
        .expect("check the feature out");
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root_commit);
    drop(base_tree);
    drop(feature_tree);
    drop(main_tree);
    Kinds {
        dir,
        topic_tip: tip,
    }
}

fn review_reader_repo(cx: &mut TestAppContext, fixture: &Kinds) -> AnyWindowHandle {
    let handle = review_branches(cx, fixture, "main", "feature/retry-policy");
    cx.simulate_window_resize(handle, size(px(1366.), px(768.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        select_file_by_name(window, "src/client.rs", cx);
    })
    .expect("select the client file");
    settle_until(cx, handle, |window, _| line_top(window, "line 1").is_some());
    handle
}

fn wide_for_split(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.simulate_window_resize(handle, size(px(1600.), px(900.)));
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("render");
    }
}

fn select_file_by_name(window: &mut Window, name: &str, cx: &mut gpui_kit::App) {
    window.press("ctrl-g", cx);
    window.render_frame(cx);
    window.input(name, cx);
    window.render_frame(cx);
    window.press("enter", cx);
    window.render_frame(cx);
}

fn on_screen_line(window: &Window, text: &str) -> Option<ElementSnapshot> {
    let body = window.find("proofread-comparison-region").bounds();
    support::find_all_by_name(window, text)
        .into_iter()
        .find(|line| {
            let bounds = line.bounds();
            line.role() == Some(Role::Label)
                && bounds.top() >= body.top()
                && bounds.bottom() <= body.bottom()
        })
}

/// Choose a file by name from the picker, letting its search settle between
/// the keys, as a reviewer's pauses do.
fn pick_file(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-g", cx);
        window.render_frame(cx);
    })
    .expect("open the picker");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.input(name, cx);
        window.render_frame(cx);
    })
    .expect("type the name");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("choose the file");
    cx.run_until_parked();
}

fn line_top(window: &Window, text: &str) -> Option<gpui_kit::Pixels> {
    on_screen_line(window, text).map(|line| line.bounds().top())
}

#[gpui_kit::test]
fn the_page_home_and_end_keys_scroll_the_diff_and_the_arrows_move_the_selected_line_instead(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    pick_file(cx, handle, "zz/bulk.txt");
    cx.update_window(handle, |_, window, cx| {
        support::read_single_file(window, cx);
    })
    .expect("read one file at a time");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let start = line_top(window, "bulk 1").expect("the first line is on screen");
        window.press("escape", cx);
        window.press("enter", cx);
        window.press("down", cx);
        window.render_frame(cx);
        let after_down = line_top(window, "bulk 1").expect("one step keeps line 1 in view");
        assert_eq!(
            after_down, start,
            "Down moves the selected line and leaves the diff where it is while the line is on screen"
        );
        assert!(
            window.try_find("proofread-selected-line").is_some(),
            "a line is selected"
        );
        window.press("pagedown", cx);
        window.render_frame(cx);
        assert!(
            line_top(window, "bulk 1").is_none_or(|top| top < after_down),
            "Page Down scrolls"
        );
        window.press("end", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            line_top(window, "bulk 1").is_none() && line_top(window, "bulk 120").is_some(),
            "End reaches the end of the diff"
        );
        assert!(
            try_diff_header_top(window, "src/server.rs").is_none(),
            "and at its end nothing else comes into view"
        );
        window.press("home", cx);
        window.render_frame(cx);
        assert!(
            try_diff_header_top(window, "zz/bulk.txt").is_some(),
            "Home returns to the top of the file: its header is on screen"
        );
    })
    .expect("scroll the diff from the keyboard");
}

#[gpui_kit::test]
fn a_line_wider_than_its_half_of_the_diff_wraps_so_all_of_it_is_on_screen(cx: &mut TestAppContext) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        support::choose_reading(window, cx, "proofread-diff-layout-split");
        window.render_frame(cx);
        for _ in 0..2 {
            window.press("n", cx);
            window.render_frame(cx);
            window.render_frame(cx);
        }
        let viewport = window.viewport_size();
        let lines = support::find_all_by_name(window, LONG_LINE);
        assert!(!lines.is_empty(), "the long line is drawn");
        let modified = lines
            .iter()
            .find(|line| line.bounds().left() > viewport.width / 2.)
            .expect("the modified half draws the long line");
        let bounds = modified.bounds();
        assert!(
            bounds.right() <= viewport.width,
            "the end of the long line ('max_attempts: 7') is inside the window, not clipped: {bounds:?} in {viewport:?}"
        );
        let short = on_screen_line(window, "line 21").expect("a short line below it");
        assert!(
            bounds.size.height > short.bounds().size.height * 1.5,
            "the long line continues on further rows: {bounds:?} against {:?}",
            short.bounds()
        );
    })
    .expect("read the long line");
}

fn visible_by_label(window: &Window, label: &str) -> Option<ElementSnapshot> {
    window
        .find_all_by_label(label)
        .into_iter()
        .find(|element| element.visible())
}

#[gpui_kit::test]
fn unchanged_lines_far_from_a_change_fold_expand_and_the_arrows_pass_over_them(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    // src/client.rs changes lines 3, 6 and 20 of 40: 10–16 fold.
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(line_top(window, "line 9").is_some(), "context of line 6");
        assert!(line_top(window, "line 12").is_none(), "folded");
        let number = visible_by_label(window, "Select Modified line 9").expect("line 9");
        click_element(window, &number, cx);
    })
    .expect("select line 9");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
    })
    .expect("step down");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-selected-line").as_deref(),
            Some("Selected: line 17 of src/client.rs (modified side)"),
            "Down passes over the folded lines to the next one on show"
        );
        assert!(
            line_top(window, "line 12").is_none(),
            "and leaves them folded"
        );
        let fold = visible_by_label(window, "Expand 7 unchanged lines").expect("the fold");
        click_element(window, &fold, cx);
    })
    .expect("expand the fold");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(line_top(window, "line 12").is_some(), "the fold opened");
    })
    .expect("read the expanded lines");
}

#[gpui_kit::test]
fn a_finding_on_an_expanded_line_keeps_its_fold_open_when_the_diff_is_shown_again(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let fold = visible_by_label(window, "Expand 7 unchanged lines").expect("the fold");
        click_element(window, &fold, cx);
    })
    .expect("expand the fold");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let number = visible_by_label(window, "Select Modified line 12").expect("line 12");
        click_element(window, &number, cx);
    })
    .expect("select line 12");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("c", cx);
    })
    .expect("open the composer");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Folded away", cx);
        window.render_frame(cx);
        window.press("ctrl-enter", cx);
    })
    .expect("save the finding");
    let card = "Your finding on line 12 of src/client.rs (modified side): Folded away";
    settle_until(cx, handle, |window, _| {
        support::find_all_by_name(window, card)
            .iter()
            .any(|element| element.visible())
    });
    // Reading one file at a time hands the files to the diff again, which
    // folds every unchanged run back up.
    cx.update_window(handle, |_, window, cx| {
        support::read_single_file(window, cx)
    })
    .expect("read one file at a time");
    settle_until(cx, handle, |window, _| {
        support::find_all_by_name(window, card)
            .iter()
            .any(|element| element.visible())
            && line_top(window, "line 12").is_some()
    });
}

fn change_position(window: &Window) -> String {
    support::change_indicator(window).unwrap_or_default()
}

fn change_note(window: &Window) -> String {
    label_of(window, "proofread-change-note").unwrap_or_default()
}

fn marked_lines(window: &Window) -> Vec<gpui_kit::Pixels> {
    window
        .find_all_by_label("Current change")
        .iter()
        .map(|marker| marker.bounds().top())
        .collect()
}

#[gpui_kit::test]
fn a_change_is_a_run_of_changed_lines_marked_in_the_diff_and_leaving_the_file_is_said(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        let file = file_position(window);
        assert!(
            change_position(window).starts_with("Change 1 of 3"),
            "three separate edits are three changes: {}",
            change_position(window)
        );
        let first = marked_lines(window);
        assert!(
            !first.is_empty(),
            "the current change is marked in the diff itself"
        );

        window.press("n", cx);
        window.render_frame(cx);
        assert!(change_position(window).starts_with("Change 2 of 3"));
        assert_eq!(
            file_position(window),
            file,
            "n stays in the file between its changes"
        );
        let second = marked_lines(window);
        assert!(
            !second.is_empty() && second != first,
            "the mark follows the change"
        );

        window.press("n", cx);
        window.render_frame(cx);
        assert_eq!(
            change_note(window),
            "",
            "a step inside the file says nothing: it takes no line from the diff"
        );

        window.press("n", cx);
        window.render_frame(cx);
        assert_ne!(file_position(window), file, "n at the last change moved on");
        assert_eq!(
            change_note(window),
            "Moved to the next file",
            "the step out of the file is announced"
        );
    })
    .expect("step through the changes");
}

/// `main` has a shop with a block at its top; `feature/quiet` indents lines 8
/// and 36 anew, edits line 22 and moves the block to the end. The second file
/// differs in whitespace alone.
fn quiet_repo() -> Kinds {
    const BLOCK: &str =
        "fn price(count: usize) {\n    let total = count * 3;\n    charge(total);\n}\n";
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
    let lines = |edited: bool| -> String {
        (5..=40)
            .map(|line| match line {
                8 | 36 if edited => format!("    line {line}\n"),
                22 if edited => "line 22 edited\n".to_owned(),
                other => format!("line {other}\n"),
            })
            .collect()
    };
    let commit = |branch: &str, shop: String, layout: &str, parents: &[&git2::Commit<'_>]| {
        let files = [
            ("src/layout.rs", layout.as_bytes().to_vec(), 0o100_644),
            ("src/shop.rs", shop.into_bytes(), 0o100_644),
        ];
        repository
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                branch,
                &tree(&repository, &files),
                parents,
            )
            .expect("a commit")
    };
    let root = commit(
        "main",
        format!("{BLOCK}{}", lines(false)),
        "one\ntwo\n",
        &[],
    );
    let root = repository.find_commit(root).expect("the root");
    let topic_tip = commit(
        "feature/quiet",
        format!("{}{BLOCK}", lines(true)),
        "one\n  two\n",
        &[&root],
    );
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("populate the working tree");
    drop(root);
    Kinds { dir, topic_tip }
}

fn review_quiet_repo(cx: &mut TestAppContext, fixture: &Kinds) -> AnyWindowHandle {
    let handle = review_branches(cx, fixture, "main", "feature/quiet");
    cx.simulate_window_resize(handle, size(px(1366.), px(1000.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        select_file_by_name(window, "src/shop.rs", cx);
    })
    .expect("select the shop");
    settle_until(cx, handle, |window, _| {
        change_position(window).starts_with("Change 1 of 5")
    });
    handle
}

#[gpui_kit::test]
fn w_hides_whitespace_changes_says_so_on_the_file_and_stays_at_the_change(cx: &mut TestAppContext) {
    const SAID: &str = "proofread-file-whitespace/src/shop.rs";
    let fixture = quiet_repo();
    let handle = review_quiet_repo(cx, &fixture);
    let press = |cx: &mut TestAppContext, key: &str| {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press a key");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("draw");
    };
    // The block taken out, line 8, then the edited line 22.
    press(cx, "n");
    press(cx, "n");
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 3 of 5"));
        assert_eq!(label_of(window, SAID), None);
    })
    .expect("at the edited line");

    press(cx, "w");
    cx.update_window(handle, |_, window, _| {
        assert!(
            change_position(window).starts_with("Change 2 of 3"),
            "the edited line is still the current change: {}",
            change_position(window)
        );
        assert_eq!(
            label_of(window, SAID).as_deref(),
            Some("Whitespace changes hidden on 2 lines")
        );
        assert_eq!(
            label_of(window, "proofread-file-counts/src/shop.rs").as_deref(),
            Some("5 lines added, 5 removed")
        );
        assert_eq!(
            label_of(window, "proofread-diff-view-menu").as_deref(),
            Some("View · Continuous · Unified · Whitespace hidden · Merge base")
        );
    })
    .expect("read with whitespace hidden");

    press(cx, "w");
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 3 of 5"));
        assert_eq!(label_of(window, SAID), None);
    })
    .expect("read every change again");

    press(cx, "[");
    press(cx, "w");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-file-whitespace/src/layout.rs").as_deref(),
            Some("Whitespace changes hidden on 1 line"),
            "a file with nothing else changed does not look unchanged"
        );
        assert_ne!(
            label_of(window, "proofread-header-note/src/layout.rs").as_deref(),
            Some("No lines changed")
        );
    })
    .expect("the file that differs in whitespace alone");
}

#[gpui_kit::test]
fn hiding_whitespace_in_one_file_shows_the_change_the_heading_names_and_opens_no_fold(
    cx: &mut TestAppContext,
) {
    let fixture = quiet_repo();
    let handle = review_quiet_repo(cx, &fixture);
    cx.simulate_window_resize(handle, size(px(1366.), px(400.)));
    let step = |cx: &mut TestAppContext, act: &dyn Fn(&mut Window, &mut gpui_kit::App)| {
        cx.update_window(handle, |_, window, cx| act(window, cx))
            .expect("act");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .expect("draw");
    };
    step(cx, &|window, cx| support::read_single_file(window, cx));
    for key in ["n", "n", "w"] {
        step(cx, &|window, cx| window.press(key, cx));
    }
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 2 of 3"));
        assert!(
            line_top(window, "line 22 edited").is_some(),
            "it is on screen"
        );
    })
    .expect("at the edited line");

    // Back to line 8, whose only change is its indentation.
    for key in ["w", "p", "w"] {
        step(cx, &|window, cx| window.press(key, cx));
    }
    cx.update_window(handle, |_, window, _| {
        assert!(
            line_top(window, "line 12").is_none(),
            "the lines around a change just hidden stay folded"
        );
    })
    .expect("with line 8 unchanged");
}

#[gpui_kit::test]
fn the_toggle_stays_in_a_file_that_has_no_line_left_to_show(cx: &mut TestAppContext) {
    let fixture = quiet_repo();
    let handle = review_quiet_repo(cx, &fixture);
    let press = |cx: &mut TestAppContext, key: &str| {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press a key");
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("draw");
        }
    };
    press(cx, "[");
    for _ in 0..2 {
        press(cx, "w");
        cx.update_window(handle, |_, window, _| {
            let selected = selected_row(window).expect("a file is selected");
            assert!(selected.contains("layout.rs"), "{selected}");
        })
        .expect("still in the first file");
    }
}

#[gpui_kit::test]
fn a_finding_on_a_line_whose_change_is_hidden_is_still_drawn(cx: &mut TestAppContext) {
    let fixture = quiet_repo();
    let handle = review_quiet_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let number = visible_by_label(window, "Select Modified line 32").expect("line 32");
        click_element(window, &number, cx);
    })
    .expect("select the line indented anew");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("c", cx);
    })
    .expect("open the composer");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Why indent this", cx);
        window.render_frame(cx);
        window.press("ctrl-enter", cx);
    })
    .expect("save the finding");
    let card = "Your finding on line 32 of src/shop.rs (modified side): Why indent this";
    let drawn = |window: &Window| {
        support::find_all_by_name(window, card)
            .iter()
            .any(|element| element.visible())
    };
    settle_until(cx, handle, |window, _| drawn(window));
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "hide whitespace");
    })
    .expect("hide whitespace changes from the palette");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-whitespace/src/shop.rs").is_some() && drawn(window)
    });
}

#[gpui_kit::test]
fn a_block_that_moved_says_where_to_and_where_from(cx: &mut TestAppContext) {
    const SAID: &str = "proofread-file-moved/src/shop.rs";
    let fixture = quiet_repo();
    let handle = review_quiet_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            label_of(window, SAID).as_deref(),
            Some("4 lines moved to line 37")
        );
        assert!(
            visible_by_label(window, "4 lines moved from line 1").is_some(),
            "the block's new place is marked in the diff as well"
        );
        window.press("n", cx);
        window.render_frame(cx);
        assert_eq!(label_of(window, SAID), None, "line 8 moved nowhere");
        for _ in 0..3 {
            window.press("n", cx);
        }
        window.render_frame(cx);
        assert_eq!(
            label_of(window, SAID).as_deref(),
            Some("4 lines moved from line 1")
        );
    })
    .expect("read the moved block");
}

#[gpui_kit::test]
fn the_keys_are_shown_on_the_controls_they_belong_to_and_no_line_of_hints_remains(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for gone in [
            "proofread-files-hint",
            "proofread-keys-hint",
            "proofread-keys-toggle",
        ] {
            assert!(
                window.try_find(gone).is_none(),
                "{gone}: the permanent line of key hints is gone"
            );
        }
        window.click("proofread-diff-view-menu", cx);
        window.render_frame(cx);
        for heading in [
            "How files are shown · O",
            "Diff layout · V",
            "Whitespace · W",
        ] {
            assert!(
                window.find_by_label(heading).visible(),
                "the View menu names the key of each choice: {heading}"
            );
        }
        window.press("escape", cx);
    })
    .expect("the keys on their controls");
}

#[gpui_kit::test]
fn the_diffs_keys_work_right_after_a_choice_in_the_view_menu(cx: &mut TestAppContext) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::read_single_file(window, cx);
    })
    .expect("choose Single file");
    // The menu closes and gives the keyboard back when the choice is done.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let file = file_position(window);
        window.press("]", cx);
        window.render_frame(cx);
        assert_ne!(file_position(window), file, "] goes to the next file");
        window.press("v", cx);
        window.render_frame(cx);
        assert!(support::is_chosen(window, "proofread-diff-layout-split"));
        window.press("escape", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-main-area").focused(),
            Some(true),
            "Escape goes to the file list and Enter from it to the diff"
        );
    })
    .expect("read on after a choice");
}

#[gpui_kit::test]
fn o_and_v_switch_how_the_diff_is_read_and_are_letters_in_a_text_field(cx: &mut TestAppContext) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            support::is_chosen(window, "proofread-files-view-continuous")
                && support::is_chosen(window, "proofread-diff-layout-unified"),
            "Continuous and Unified are the defaults"
        );
        window.click("proofread-file-name-filter", cx);
        window.input("ov", cx);
        window.render_frame(cx);
        assert!(
            support::is_chosen(window, "proofread-files-view-continuous")
                && support::is_chosen(window, "proofread-diff-layout-unified"),
            "typing `ov` in the name filter switches nothing"
        );
        window.press("backspace", cx);
        window.press("backspace", cx);
        window.render_frame(cx);
        click_selected_row(window, cx);
        window.press("o", cx);
        window.render_frame(cx);
        assert!(
            support::is_chosen(window, "proofread-files-view-single"),
            "`o` reads one file at a time"
        );
        window.press("v", cx);
        window.render_frame(cx);
        assert!(
            support::is_chosen(window, "proofread-diff-layout-split"),
            "`v` draws the diff side by side"
        );
        window.press("enter", cx);
        window.press("o", cx);
        window.press("v", cx);
        window.render_frame(cx);
        assert!(
            support::is_chosen(window, "proofread-files-view-continuous")
                && support::is_chosen(window, "proofread-diff-layout-unified"),
            "the same keys work with the keyboard in the diff"
        );
    })
    .expect("switch with the keys");
}

#[gpui_kit::test]
fn a_notice_about_a_file_with_no_text_diff_is_about_that_file_and_not_the_others(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-unsupported-artifacts").is_none(),
            "no comparison-wide 'without a text diff' band in a branch review"
        );
        assert!(
            file_rows(window)
                .iter()
                .any(|row| row.contains("assets/logo.bin") && row.contains("no text diff")),
            "the list says which file has none: {:?}",
            file_rows(window)
        );
        assert!(
            window.try_find("proofread-selected-no-text").is_none(),
            "a file with a text diff has no 'no text diff' notice"
        );
    })
    .expect("read a text file");

    cx.update_window(handle, |_, window, cx| {
        support::read_single_file(window, cx)
    })
    .expect("read one file at a time");
    pick_file(cx, handle, "logo.bin");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let notice = label_of(window, "proofread-selected-no-text").unwrap_or_else(|| {
            panic!(
                "the selected file says why it has no text diff: {} {:?}",
                file_position(window),
                selected_row(window)
            )
        });
        assert!(
            notice.contains("assets/logo.bin"),
            "the notice is about the selected file: {notice}"
        );
        let cover = window.find("proofread-selected-no-text").bounds();
        for neighbour in ["line 1", "alpha"] {
            if let Some(line) = on_screen_line(window, neighbour) {
                assert!(
                    cover.contains(&line.bounds().center()),
                    "a neighbouring file's line `{neighbour}` is not left showing beside this file's notice: {:?} outside {cover:?}",
                    line.bounds()
                );
            }
        }
    })
    .expect("select the binary file");

    cx.update_window(handle, |_, window, cx| {
        window.press("]", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-selected-no-text").is_none(),
            "the notice goes with the file"
        );
    })
    .expect("move on from the binary file");

    pick_file(cx, handle, "src/client.rs");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            line_top(window, "line 1").is_some(),
            "the diff is drawn again for a file that has one"
        );
    })
    .expect("return to a text file");

    cx.update_window(handle, |_, window, cx| {
        support::read_continuously(window, cx)
    })
    .expect("read every file in one scroll");
    pick_file(cx, handle, "logo.bin");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-selected-no-text").is_none(),
            "nothing covers the scroll in one scroll"
        );
        let reason = label_of(window, "proofread-no-text-diff/assets/logo.bin")
            .expect("the binary file says in its header why it has no diff");
        assert!(reason.contains("binary file"), "{reason}");
        assert!(
            window
                .find("proofread-no-text-diff/assets/logo.bin")
                .visible(),
            "and it is on screen"
        );
    })
    .expect("the binary file in one scroll");
}

#[gpui_kit::test]
fn compare_offers_the_default_branch_as_target_and_the_checked_out_branch_as_feature(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = open_repository(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-d", cx);
        window.render_frame(cx);
    })
    .expect("open the target step");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-target/refs/heads/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("accept the default target");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-feature/refs/heads/feature/retry-policy")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("accept the checked-out feature");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-branch-title").as_deref(),
            Some("feature/retry-policy into main"),
            "Enter twice reviews the checked-out branch against the default branch"
        );
    })
    .expect("the review that opened");
}

#[gpui_kit::test]
fn with_no_repository_compare_says_why_and_leads_to_opening_one(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let open = window.find("proofread-empty-open-repository");
        assert!(open.visible());
        assert_eq!(open.label(), Some("Open repository…"));
        let sample = window.find("proofread-empty-open-sample");
        assert!(sample.visible());
        assert!(
            open.bounds().top() < sample.bounds().top()
                || open.bounds().left() < sample.bounds().left(),
            "the repository comes before the sample"
        );

        window.press("ctrl-shift-d", cx);
        window.render_frame(cx);
        let reason = label_of(window, "proofread-compare-needs-repository")
            .expect("the key says why it cannot compare yet");
        assert!(
            reason.contains("needs a repository") && reason.contains("Open"),
            "{reason}"
        );
        assert!(
            support::picker_input(window).is_some(),
            "and leads to choosing a repository"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(support::picker_input(window).is_none());

        support::start_comparison(window, cx);
    })
    .expect("compare without a repository");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-compare-needs-repository").is_some()
            && support::picker_input(window).is_some()
    });
}

#[gpui_kit::test]
fn a_mode_only_change_says_in_its_diff_header_that_the_file_became_executable(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    pick_file(cx, handle, "build.sh");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let note = label_of(window, "proofread-header-note/scripts/build.sh")
            .expect("the diff's header for the file carries the meaning of the change");
        assert_eq!(note, "Now executable (mode 100644 → 100755)");
        assert!(
            window
                .find("proofread-header-note/scripts/build.sh")
                .visible()
        );
    })
    .expect("read the mode-only file");
}

#[gpui_kit::test]
fn the_full_revision_ids_of_a_review_can_be_copied(cx: &mut TestAppContext) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    let (main_tip, merge_base) = {
        let repository = git2::Repository::open(fixture.path()).expect("the repository");
        let main = repository.revparse_single("main").expect("main").id();
        let base = repository
            .merge_base(main, fixture.topic_tip)
            .expect("a merge base");
        (main.to_string(), base.to_string())
    };
    cx.update_window(handle, |_, window, cx| {
        support::open_comparison(window, cx);
        window.click("proofread-branch-copy-ids", cx);
        window.render_frame(cx);
        let copied = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("the ids were copied");
        for (what, id) in [
            ("target", main_tip.as_str()),
            ("feature", fixture.topic_tip.to_string().as_str()),
            ("merge base", merge_base.as_str()),
        ] {
            assert!(
                copied.contains(id),
                "the copy holds the full {what} id {id}: {copied}"
            );
        }
        assert!(copied.contains("feature/retry-policy") && copied.contains("main"));
    })
    .expect("copy the ids");
}

/// The least thickness, in pixels, of a focus outline, and the least contrast
/// it has against the surface it is drawn over (WCAG 2.2 non-text contrast).
const FOCUS_MIN_THICKNESS: f32 = 2.;
const FOCUS_MIN_CONTRAST: f32 = 3.;

fn framed(window: &Window, id: &'static str) -> bool {
    framed_bounds(window, window.find(id).bounds())
}

fn framed_bounds(window: &Window, bounds: gpui_kit::Bounds<gpui_kit::Pixels>) -> bool {
    painted::outlines_around(window, bounds, 1.5)
        .into_iter()
        .any(|outline| {
            outline.thickness >= 1.
                && painted::contrast(outline.color, outline.backdrop) >= FOCUS_MIN_CONTRAST
        })
}

#[gpui_kit::test]
fn no_region_is_framed_and_the_keyboard_shows_where_it_is_inside_the_region(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        click_selected_row(window, cx);
        assert!(
            !framed(window, "proofread-list-column"),
            "no frame round the list"
        );
        assert!(
            !framed(window, "proofread-main-area"),
            "no frame round the diff"
        );
        assert!(
            selected_row_shows_keyboard(window),
            "the list with the keyboard shows it on its selected row"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            !selected_row_shows_keyboard(window),
            "Enter takes the keyboard from the list's row"
        );
        assert!(!framed(window, "proofread-main-area"));
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            selected_row_shows_keyboard(window),
            "Esc gives it back to the list"
        );
        assert!(!framed(window, "proofread-list-column"));
    })
    .expect("move the keyboard between the list and the diff");
}

fn visible_outline_around(window: &Window, bounds: gpui_kit::Bounds<gpui_kit::Pixels>) -> bool {
    painted::outlines_around(window, bounds, 6.)
        .iter()
        .any(|outline| {
            outline.thickness >= FOCUS_MIN_THICKNESS
                && painted::contrast(outline.color, outline.backdrop) >= FOCUS_MIN_CONTRAST
        })
}

#[gpui_kit::test]
fn tabbing_through_the_chrome_and_the_controls_always_shows_where_the_keyboard_is(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    // Tall enough for every heading the diff has laid out: the keyboard also
    // reaches one that is just below the window's edge.
    cx.simulate_window_resize(handle, size(px(1260.), px(900.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::focus_list_column(window, cx);
        support::show_findings(window, cx);
        let mut buttons = std::collections::BTreeSet::new();
        for step in 0..60 {
            window.press("tab", cx);
            window.render_frame(cx);
            for element in window
                .elements()
                .into_iter()
                .filter(|element| element.focused() == Some(true))
            {
                let name = element.label().unwrap_or_default().to_owned();
                match element.role() {
                    Some(Role::Button) => {
                        buttons.insert(name.clone());
                        assert!(
                            visible_outline_around(window, element.bounds()),
                            "step {step}: the button {name:?} has the keyboard but shows no \
                             outline of {FOCUS_MIN_THICKNESS}px at {FOCUS_MIN_CONTRAST}:1"
                        );
                    }
                    Some(Role::Region) => {
                        assert!(
                            !framed_bounds(window, element.bounds()),
                            "step {step}: the region {name:?} is framed; the boards draw no \
                             frame round a region"
                        );
                    }
                    _ => {}
                }
            }
        }
        assert!(
            buttons.len() >= 11,
            "the tour reached the controls: {buttons:?}"
        );
        assert!(window.try_find("proofread-write-finding").is_some());
        assert!(buttons.contains("Finding"), "{buttons:?}");
    })
    .expect("tab through the window");
}

#[gpui_kit::test]
fn after_tab_no_region_has_even_a_one_pixel_focus_frame(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        support::focus_list_column(window, cx);
        window.press("ctrl-b", cx);
        window.render_frame(cx);
        assert!(window.find("proofread-sidebar").visible());
        let mut visited = std::collections::BTreeSet::new();
        for step in 0..60 {
            window.press("tab", cx);
            window.render_frame(cx);
            for element in window.elements().into_iter().filter(|element| {
                element.focused() == Some(true) && element.role() == Some(Role::Region)
            }) {
                let name = element.label().unwrap_or_default().to_owned();
                assert!(
                    !framed_bounds(window, element.bounds()),
                    "step {step}: the region {name:?} has a focus frame"
                );
                visited.insert(name);
            }
        }
        assert!(
            visited.len() >= 3 && visited.contains("Repository sidebar"),
            "the sidebar, list column and main area each took the keyboard: {visited:?}"
        );
    })
    .expect("tab through the regions");
}

fn selected_row_shows_keyboard(window: &Window) -> bool {
    let row = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .find(|row| row.selected() == Some(true) && row.visible())
        .expect("a selected row")
        .bounds();
    painted::outlines_around(window, row, 1.5)
        .iter()
        .any(|outline| {
            outline.thickness >= 1.
                && painted::contrast(outline.color, outline.backdrop) >= FOCUS_MIN_CONTRAST
        })
        && !selected_row_has_focus_bar(window)
}

fn selected_row_has_focus_bar(window: &Window) -> bool {
    let scale = window.scale_factor();
    let row = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .find(|row| row.selected() == Some(true) && row.visible())
        .expect("a selected row")
        .bounds();
    let quads = window.painted_quads();
    quads.iter().enumerate().any(|(index, quad)| {
        let (left, top) = (quad.bounds.left().0 / scale, quad.bounds.top().0 / scale);
        let (width, height) = (
            quad.bounds.size.width.0 / scale,
            quad.bounds.size.height.0 / scale,
        );
        let Some(color) = quad.background.as_solid().filter(|color| color.a > 0.99) else {
            return false;
        };
        let surface = quads[..index]
            .iter()
            .rev()
            .filter(|below| {
                below.bounds.left().0 / scale <= left + 0.5
                    && below.bounds.top().0 / scale <= top + 0.5
                    && below.bounds.bottom().0 / scale >= (top + height) - 0.5
            })
            .find_map(|below| below.background.as_solid().filter(|c| c.a > 0.99))
            .unwrap_or(gpui_kit::white());
        (left - f32::from(row.left())).abs() <= 1.
            && (top - f32::from(row.top())).abs() <= 3.
            && (3. ..=8.).contains(&width)
            && height >= f32::from(row.size.height) - 4.
            && painted::contrast(color, surface) >= FOCUS_MIN_CONTRAST
    })
}

#[gpui_kit::test]
fn the_selected_file_looks_different_when_the_list_has_the_keyboard_than_when_it_does_not(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        click_selected_row(window, cx);
        assert!(
            selected_row_shows_keyboard(window),
            "with the keyboard in the list the selected row carries a ring"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            !selected_row_shows_keyboard(window),
            "with the keyboard in the diff the same row shows no bar: it is selected, not live"
        );
        assert_eq!(
            selected_row(window).map(|_| true),
            Some(true),
            "it is still the selected row"
        );
    })
    .expect("compare the selected row in both states");
}

#[gpui_kit::test]
fn a_finding_row_that_has_the_keyboard_is_outlined_and_the_list_gives_it_back(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    // A finding, written as a reviewer does: the list, the diff, `c`, the words.
    support::write_finding_on(cx, handle, 2);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Why is this here?", cx);
        window.press("ctrl-enter", cx);
    })
    .expect("save the finding");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::show_findings(window, cx);
        let mut reached = false;
        for _ in 0..40 {
            window.render_frame(cx);
            if window
                .try_find("proofread-finding-row/finding-1")
                .is_some_and(|row| row.focused() == Some(true))
            {
                reached = true;
                break;
            }
            window.press("tab", cx);
        }
        assert!(
            reached,
            "Tab reaches the finding's row: {:?}",
            support::finding_rows(window)
        );
        let row = window.find("proofread-finding-row/finding-1").bounds();
        assert!(
            visible_outline_around(window, row),
            "the row that has the keyboard is outlined"
        );
        window.press("shift-tab", cx);
        window.render_frame(cx);
        assert!(
            !visible_outline_around(
                window,
                window.find("proofread-finding-row/finding-1").bounds()
            ),
            "the row that lost it is not"
        );
    })
    .expect("tab to the row and away");
}

#[gpui_kit::test]
fn a_dialog_is_edged_by_a_hairline_and_the_keyboard_goes_back_when_it_closes(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-g", cx);
        window.render_frame(cx);
    })
    .expect("open the picker");
    // Let the dialog finish appearing: a fading dialog paints nothing yet.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let outlines =
            painted::outlines_around(window, window.find("proofread-picker").bounds(), 6.);
        assert!(
            outlines
                .iter()
                .any(|outline| outline.thickness >= 1. && outline.thickness < FOCUS_MIN_THICKNESS),
            "the open picker has the popover hairline"
        );
        assert!(
            outlines
                .iter()
                .all(|outline| outline.thickness < FOCUS_MIN_THICKNESS),
            "and no heavier frame"
        );
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .expect("close the picker");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_none());
        assert!(
            selected_row_shows_keyboard(window),
            "closing it returns the keyboard to the list's selected row"
        );
    })
    .expect("after the picker");
}

/// One commit adding a text file and a binary file with a long name.
fn binary_commit_repo() -> Kinds {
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
    let files: Vec<(&str, Vec<u8>, u32)> = vec![
        ("notes.txt", b"one\ntwo\n".to_vec(), 0o100_644),
        (
            "drawings/ground-floor/evacuation-routes-and-assembly-points.png",
            vec![0, 1, 2, 3, 255],
            0o100_644,
        ),
    ];
    let files = tree(&repository, &files);
    let tip = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Add the notes and a drawing",
            &files,
            &[],
        )
        .expect("the commit");
    drop(files);
    Kinds {
        dir,
        topic_tip: tip,
    }
}

#[gpui_kit::test]
fn a_file_without_a_text_diff_says_so_once_in_its_own_header_and_wraps(cx: &mut TestAppContext) {
    const DRAWING: &str = "drawings/ground-floor/evacuation-routes-and-assembly-points.png";
    let fixture = binary_commit_repo();
    let reason_id = format!("proofread-no-text-diff/{DRAWING}");
    let handle = open_repository_until(cx, &fixture, |window| {
        window.try_find(reason_id.clone()).is_some()
            && window.try_find("proofread-file-indicator").is_some()
    });
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-unsupported-artifacts").is_none());
        assert!(window.try_find("proofread-file-banner").is_none());
        let said: Vec<_> = window
            .find_all_by_role(Role::Status)
            .into_iter()
            .filter(|row| {
                row.label()
                    .is_some_and(|label| label.contains("no text diff to show"))
            })
            .collect();
        assert_eq!(said.len(), 1, "said once: {:?}", {
            said.iter().map(|row| row.label()).collect::<Vec<_>>()
        });
        let caption = window.find("proofread-commit-header").bounds();
        let reason = window.find(reason_id.clone());
        let viewport = window.viewport_size();
        assert!(
            reason.bounds().top() >= caption.bottom(),
            "the sentence is in the scroll, under the row"
        );
        let line = window.find("proofread-file-indicator").bounds().size.height;
        assert!(
            reason.bounds().right() <= viewport.width,
            "the sentence is not cut at the window's edge: {:?}",
            reason.bounds()
        );
        let _ = line;
        let label = reason.label().unwrap_or_default().to_owned();
        assert!(
            !label.contains("git/blob") && !label.contains("does not present this artifact"),
            "plain words: {label}"
        );
        assert!(
            label.contains("binary file") && label.contains("no text diff"),
            "it says what the matter is: {label}"
        );
    })
    .expect("the header at the minimum window");
}

#[gpui_kit::test]
fn stepping_past_either_end_of_the_review_says_so_instead_of_repeating_an_old_status(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.press("end", cx);
        window.render_frame(cx);
        let last_file = file_position(window);
        for _ in 0..10 {
            window.press("n", cx);
            window.render_frame(cx);
        }
        assert_eq!(
            file_position(window),
            last_file,
            "there is no file past the last"
        );
        for _ in 0..2 {
            window.press("n", cx);
            window.render_frame(cx);
            assert_eq!(
                change_note(window),
                "This is the last change of the review",
                "n at the end of the review says so"
            );
        }
        window.press("home", cx);
        window.render_frame(cx);
        window.press("p", cx);
        window.render_frame(cx);
        assert_eq!(
            change_note(window),
            "This is the first change of the review",
            "p at the start of the review says so"
        );
    })
    .expect("step past both ends");
}

/// `main` holds a README; `feature` adds two files with the same name in
/// different folders.
fn twin_repo() -> Kinds {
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
    let base: Vec<(&str, Vec<u8>, u32)> = vec![("README.md", b"hello\n".to_vec(), 0o100_644)];
    let base_tree = tree(&repository, &base);
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Start",
            &base_tree,
            &[],
        )
        .expect("the root");
    let root = repository.find_commit(root).expect("root commit");
    let mut feature = base.clone();
    feature.push(("billing/retry/config.rs", b"a\n".to_vec(), 0o100_644));
    feature.push(("shipping/queue/config.rs", b"b\n".to_vec(), 0o100_644));
    let feature_tree = tree(&repository, &feature);
    let tip = repository
        .commit(
            Some("refs/heads/feature"),
            &signature,
            &signature,
            "Add configs",
            &feature_tree,
            &[&root],
        )
        .expect("the feature commit");
    drop(feature_tree);
    drop(base_tree);
    drop(root);
    Kinds {
        dir,
        topic_tip: tip,
    }
}

#[gpui_kit::test]
fn two_files_with_the_same_name_are_told_apart_by_the_directory_they_are_listed_under(
    cx: &mut TestAppContext,
) {
    let fixture = twin_repo();
    let handle = review_branches(cx, &fixture, "main", "feature");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let rows: Vec<_> = window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .filter(|row| {
                row.visible() && row.label().is_some_and(|label| label.contains("config.rs"))
            })
            .collect();
        assert_eq!(rows.len(), 2, "both twins are listed");
        let folders: Vec<_> = window
            .find_all_by_role(Role::TreeItem)
            .into_iter()
            .filter(|folder| folder.visible())
            .filter(|folder| {
                folder.label().is_some_and(|label| {
                    label.starts_with("Folder billing/retry,")
                        || label.starts_with("Folder shipping/queue,")
                })
            })
            .collect();
        assert_eq!(folders.len(), 2, "each folder heads its files");
        for (folder, row) in folders.iter().zip(&rows) {
            assert!(
                folder.bounds().bottom() <= row.bounds().top() + px(1.),
                "a folder stands above the file it holds"
            );
        }
        let labels: Vec<_> = rows.iter().filter_map(|row| row.label()).collect();
        assert!(
            labels
                .iter()
                .any(|label| label.ends_with("billing/retry/config.rs"))
        );
        assert!(
            labels
                .iter()
                .any(|label| label.ends_with("shipping/queue/config.rs"))
        );
    })
    .expect("list the twins");
}

#[gpui_kit::test]
fn the_column_has_tabs_with_counts_and_the_files_are_grouped_by_directory(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    tall(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let strip: Vec<_> = window
            .find_all_by_role(Role::Tab)
            .into_iter()
            .filter_map(|tab| tab.label().map(str::to_owned))
            .collect();
        assert_eq!(
            strip,
            ["Files · 9", "Findings · 0", "Commits · 1"],
            "a local review has no forge, so no Threads tab"
        );
        assert_eq!(
            window.find_all_by_label("Files · 9")[0].selected(),
            Some(true),
            "the Files tab is the one that is open"
        );
        let folders: Vec<String> = window
            .find_all_by_role(Role::TreeItem)
            .into_iter()
            .filter(|folder| folder.visible())
            .filter_map(|folder| folder.label().map(str::to_owned))
            .collect();
        for directory in ["assets", "docs", "src"] {
            assert!(
                folders
                    .iter()
                    .any(|folder| folder.starts_with(&format!("Folder {directory},"))),
                "the files are grouped under `{directory}`: {folders:#?}"
            );
        }
        assert!(!window.find_all_by_label("lib.rs").is_empty());
    })
    .expect("the tab strip and the groups");
}

#[gpui_kit::test]
fn the_name_filter_narrows_the_list_as_the_reviewer_types_and_says_what_it_hides(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    tall(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        let field = window.find("proofread-file-name-filter").bounds().center();
        window.pointer_down(field, MouseButton::Left, cx);
        window.pointer_up(field, MouseButton::Left, cx);
        window.input("docs", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let rows: Vec<String> = file_rows(window)
            .into_iter()
            .filter(|label| label.contains(": "))
            .collect();
        assert_eq!(rows.len(), 2, "only the files named docs remain: {rows:#?}");
        assert_eq!(
            label_of(window, "proofread-file-name-filter-summary").as_deref(),
            Some("2 of 9 files match “docs” · 7 hidden by the name")
        );

        let before = file_position(window);
        window.press("[", cx);
        window.press("]", cx);
        window.press("n", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(file_position(window), before, "typing moved no file");
        assert_eq!(
            label_of(window, "proofread-file-name-filter-summary").as_deref(),
            Some("0 of 9 files match “docs[]n” · 9 hidden by the name"),
            "the characters went into the field"
        );
        assert!(window.try_find("proofread-files-name-empty").is_some());
        for _ in 0..8 {
            window.press("backspace", cx);
        }
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-file-name-filter-summary")
                .is_none(),
            "an empty filter hides nothing and says nothing"
        );
        assert_eq!(
            file_rows(window)
                .into_iter()
                .filter(|label| label.contains(": "))
                .count(),
            9
        );
    })
    .expect("filter by name");
}

#[gpui_kit::test]
fn brackets_move_to_the_previous_and_next_file_from_the_list_and_from_the_diff(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    tall(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        click_selected_row(window, cx);
        window.press("]", cx);
        window.press("]", cx);
        assert_eq!(file_position(window), "File 3 of 9");
        window.press("[", cx);
        assert_eq!(file_position(window), "File 2 of 9", "from the list");
        window.press("enter", cx);
        window.press("]", cx);
        assert_eq!(file_position(window), "File 3 of 9");
        window.press("[", cx);
        window.press("[", cx);
        assert_eq!(file_position(window), "File 1 of 9", "from the diff");
    })
    .expect("step with brackets");
}

#[gpui_kit::test]
fn the_title_bar_names_the_repository_and_the_sidebar_keeps_the_branch_name_readable(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    // Reading a review collapses the sidebar; the branch status is in it.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-b", cx);
    })
    .expect("show the sidebar");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find("proofread-titlebar-repository")
                .label()
                .is_some(),
            "the title bar names the repository"
        );
        let head = window.find("proofread-repository-head");
        assert!(
            head.label()
                .unwrap_or_default()
                .contains("feature/retry-policy"),
            "the branch is named in full: {:?}",
            head.label()
        );
        assert!(
            head.bounds().right() <= window.find("proofread-sidebar").bounds().right(),
            "the branch status stays inside the sidebar: {:?}",
            head.bounds()
        );
        let chooser = window.find("proofread-titlebar-repository").bounds();
        assert!(chooser.right() <= window.viewport_size().width);
    })
    .expect("read the title bar and the sidebar");
}

#[gpui_kit::test]
fn a_rename_without_edits_leads_its_block_with_the_word_renamed_beside_the_path(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        select_row(
            window,
            "Renamed from guide.txt, no content change: docs/guide.txt",
            cx,
        );
        window.render_frame(cx);
        let note = label_of(window, "proofread-header-note/docs/guide.txt")
            .expect("the block's own header carries the meaning of the change");
        assert!(
            note.starts_with("Renamed"),
            "the status word leads, so a block of +0 −0 never reads as nothing changed: {note}"
        );
    })
    .expect("read the rename-only file");
}

#[gpui_kit::test]
fn the_comparison_tool_chooser_is_drawn_only_where_a_second_tool_is_offered(
    cx: &mut TestAppContext,
) {
    let fixture = kinds();
    let handle = review_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-comparison-tool-selector")
                .is_none(),
            "a chooser of one tool is not drawn"
        );
        assert!(window.try_find("proofread-comparison-tool-text").is_none());
        assert!(window.try_find("proofread-comparison-tool-label").is_none());
        assert!(window.try_find("proofread-main-area-header").is_none());
    })
    .expect("read the bar");
}

#[gpui_kit::test]
fn pressing_enter_after_typing_a_repository_path_opens_it(cx: &mut TestAppContext) {
    let fixture = kinds();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .expect("type the path and press Enter");
    settle_until(cx, handle, |window, _| {
        support::can_compare(window) && window.find_all_by_role(Role::ListItem).len() >= 2
    });
}

#[gpui_kit::test]
fn the_header_names_the_selected_file_so_a_scrolled_viewport_is_not_mistaken_for_it(
    cx: &mut TestAppContext,
) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            support::read_path(window).as_deref(),
            Some("src/client.rs"),
            "the header says which file it is about"
        );
        window.press("]", cx);
        window.render_frame(cx);
        assert_ne!(
            support::read_path(window).as_deref(),
            Some("src/client.rs"),
            "and follows the selection"
        );
    })
    .expect("read the header");
}

mod one_file_at_a_time {
    use super::*;
    use gpui_kit::ScrollDelta;

    fn review_reader_repo(cx: &mut TestAppContext, fixture: &Kinds) -> AnyWindowHandle {
        let handle = super::review_reader_repo(cx, fixture);
        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx)
        })
        .expect("read one file at a time");
        handle
    }

    const FILES: [(&str, &str); 3] = [
        ("src/client.rs", "line 3 edited"),
        ("src/server.rs", "BETA"),
        ("zz/bulk.txt", "bulk 1"),
    ];

    fn in_diff_pane(window: &Window, label: &str) -> bool {
        let pane = window.find("proofread-main-area").bounds();
        support::find_all_by_name(window, label)
            .iter()
            .any(|element| {
                element.role() != Some(Role::ListItem) && element.bounds().left() >= pane.left()
            })
    }

    fn assert_only(window: &Window, own: &str, when: &str) {
        for (path, line) in FILES {
            if path == own {
                continue;
            }
            assert!(
                !in_diff_pane(window, &format!("Collapse {path}")),
                "{when}: the heading of {path} is not in the pane of {own}"
            );
            assert!(
                !in_diff_pane(window, line),
                "{when}: a line of {path} (`{line}`) is not in the pane of {own}"
            );
        }
        for path in ["docs/handbook.md", "scripts/build.sh", "assets/logo.bin"] {
            if path == own {
                continue;
            }
            assert!(
                !in_diff_pane(window, &format!("Collapse {path}")),
                "{when}: the heading of {path} is not in the pane of {own}"
            );
        }
        if let Some(shown) = shown_path(window) {
            assert_eq!(
                shown, own,
                "{when}: the file that is named is the file shown"
            );
        }
    }

    fn shown_path(window: &Window) -> Option<String> {
        support::read_path(window)
    }

    fn read_in_the_diff(window: &mut Window, cx: &mut gpui_kit::App) {
        window.press("escape", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(window.find("proofread-main-area").focused(), Some(true));
    }

    fn assert_only_after_scrolling(window: &mut Window, own: &str, cx: &mut gpui_kit::App) {
        read_in_the_diff(window, cx);
        for _ in 0..4 {
            window.press("pagedown", cx);
            window.render_frame(cx);
        }
        window.press("end", cx);
        window.render_frame(cx);
        assert_only(window, own, "after End");
        for _ in 0..3 {
            window.scroll(
                "diff-body",
                ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-4000.))),
                cx,
            );
            window.render_frame(cx);
        }
        assert_only(window, own, "after the wheel");
        window.press("home", cx);
        window.render_frame(cx);
        assert_only(window, own, "after Home");
    }

    #[gpui_kit::test]
    fn a_file_with_no_text_change_is_shown_alone_with_its_own_statement(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        pick_file(cx, handle, "build.sh");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_only(window, "scripts/build.sh", "mode-only file");
            assert!(
                in_diff_pane(window, "Collapse scripts/build.sh"),
                "the file's own heading is on screen"
            );
            assert!(
                label_of(window, "proofread-file-banner/scripts/build.sh")
                    .is_some_and(|label| label.contains("Mode changed")),
                "it says what happened to it"
            );
            assert_only_after_scrolling(window, "scripts/build.sh", cx);
        })
        .expect("read the mode-only file");

        pick_file(cx, handle, "handbook.md");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_only(window, "docs/handbook.md", "rename-only file");
            assert_only_after_scrolling(window, "docs/handbook.md", cx);
        })
        .expect("read the rename-only file");

        pick_file(cx, handle, "logo.bin");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(label_of(window, "proofread-selected-no-text").is_some());
            assert_only(window, "assets/logo.bin", "binary file");
            assert_only_after_scrolling(window, "assets/logo.bin", cx);
        })
        .expect("read the binary file");
    }

    #[gpui_kit::test]
    fn a_text_file_between_two_others_is_shown_alone_at_every_scroll_position(
        cx: &mut TestAppContext,
    ) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        pick_file(cx, handle, "src/server.rs");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(in_diff_pane(window, "BETA"), "its own change is drawn");
            assert_only(window, "src/server.rs", "on selection");
            assert_only_after_scrolling(window, "src/server.rs", cx);
        })
        .expect("read the middle file");

        pick_file(cx, handle, "src/client.rs");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_only(window, "src/client.rs", "the first text file");
            assert_only_after_scrolling(window, "src/client.rs", cx);
        })
        .expect("read the client file");
    }

    #[gpui_kit::test]
    fn selecting_another_file_shows_it_from_its_top(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
            window.press("end", cx);
            window.render_frame(cx);
            assert!(
                line_top(window, "bulk 1").is_some(),
                "a new file starts at its top"
            );
            read_in_the_diff(window, cx);
            window.press("end", cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(
                line_top(window, "bulk 1").is_none(),
                "the long file is scrolled to its end"
            );
            assert_only(window, "zz/bulk.txt", "at its end");
            window.press("[", cx);
            window.render_frame(cx);
            assert_only(window, "src/server.rs", "after [");
            window.press("]", cx);
            window.render_frame(cx);
            assert_only(window, "zz/bulk.txt", "after ]");
            assert!(
                line_top(window, "bulk 1").is_some(),
                "a file chosen again starts at its top"
            );
        })
        .expect("move between files");
    }

    #[gpui_kit::test]
    fn stepping_across_a_file_boundary_replaces_the_diff_with_the_next_files(
        cx: &mut TestAppContext,
    ) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            assert_only(window, "src/client.rs", "start");
            for _ in 0..3 {
                window.press("n", cx);
                window.render_frame(cx);
            }
            assert_eq!(file_position(window), "File 5 of 6");
            assert_eq!(change_note(window), "Moved to the next file");
            assert_only(window, "src/server.rs", "after n across the boundary");
            assert!(in_diff_pane(window, "Collapse src/server.rs"));

            window.press("p", cx);
            window.render_frame(cx);
            assert_eq!(file_position(window), "File 4 of 6");
            assert_eq!(change_note(window), "Moved to the previous file");
            assert_eq!(
                change_position(window),
                "Change 3 of 3",
                "p lands on the last change"
            );
            assert_only(window, "src/client.rs", "after p across the boundary");
            assert!(
                !marked_lines(window).is_empty(),
                "the last change of the previous file is marked on screen"
            );
        })
        .expect("step across the boundary");
    }

    fn assert_note_is_readable(window: &Window, text: &str) {
        assert_eq!(change_note(window), text);
        let note = window.find("proofread-change-note");
        let pane = window.find("proofread-main-area").bounds();
        let viewport = window.viewport_size();
        let rem = window.rem_size();
        assert!(
            note.bounds().left() >= px(0.) && note.bounds().right() <= viewport.width,
            "the note is inside the window: {:?} in {viewport:?}",
            note.bounds()
        );
        assert!(note.bounds().bottom() <= viewport.height);
        if note.bounds().top() >= pane.top() {
            assert!(
                note.bounds().size.width >= pane.size.width - rem * 4.,
                "none of the note is cut off: {:?} in {pane:?}",
                note.bounds()
            );
        } else {
            assert!(
                note.bounds().size.width >= rem * 0.35 * text.chars().count() as f32,
                "none of the note is cut off: {:?}",
                note.bounds()
            );
        }
    }

    #[gpui_kit::test]
    fn the_end_of_the_review_is_said_in_full_at_laptop_width_and_at_the_minimum(
        cx: &mut TestAppContext,
    ) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        let minimum = cx.update(|cx| proofread::min_window_size(cx));
        for window_size in [size(px(1366.), px(768.)), minimum] {
            cx.simulate_window_resize(handle, window_size);
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
            })
            .expect("the last file");
            pick_file(cx, handle, "zz/bulk.txt");
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                for _ in 0..3 {
                    window.press("n", cx);
                    window.render_frame(cx);
                }
                assert_note_is_readable(window, "This is the last change of the review");
                assert_only(window, "zz/bulk.txt", "the last file");
            })
            .expect("the end of the review");
            pick_file(cx, handle, "assets/logo.bin");
            cx.update_window(handle, |_, window, cx| {
                window.press("p", cx);
                window.render_frame(cx);
                assert_note_is_readable(window, "This is the first change of the review");
            })
            .expect("the start of the review");
        }
    }

    #[gpui_kit::test]
    fn the_diff_keeps_half_the_window_with_every_strip_and_note_showing(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let half = window.viewport_size().height / 2.;
            for _ in 0..3 {
                assert!(
                    window.find("diff-body").bounds().size.height >= half,
                    "the diff body keeps half the window: {:?}",
                    window.find("diff-body").bounds()
                );
                window.press("n", cx);
                window.render_frame(cx);
            }
            assert!(!change_note(window).is_empty());
            assert!(
                window.find("diff-body").bounds().size.height >= half,
                "with a note: {:?}",
                window.find("diff-body").bounds()
            );
        })
        .expect("measure the diff");
        pick_file(cx, handle, "build.sh");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(label_of(window, "proofread-file-banner/scripts/build.sh").is_some());
            assert!(
                window.find("diff-body").bounds().size.height >= window.viewport_size().height / 2.,
                "with a file banner: {:?}",
                window.find("diff-body").bounds()
            );
        })
        .expect("measure the diff of a file with a banner");
    }

    #[gpui_kit::test]
    fn marking_a_file_reviewed_replaces_its_diff_with_the_next_files(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            assert_only(window, "src/client.rs", "before");
            window.press("r", cx);
            window.render_frame(cx);
            assert_only(window, "src/server.rs", "after r");
            assert!(in_diff_pane(window, "BETA"));
        })
        .expect("mark and advance");
    }

    fn end_of_diff_in_view(window: &Window, path: &str) -> bool {
        let body = window.find("diff-body").bounds();
        window
            .find_all_by_label(&format!("End of the diff of {path}"))
            .iter()
            .any(|marker| {
                marker.bounds().top() >= body.top() && marker.bounds().bottom() <= body.bottom()
            })
    }

    #[gpui_kit::test]
    fn the_end_of_the_files_diff_is_marked_where_it_ends(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("]", cx);
            window.render_frame(cx);
            assert!(
                end_of_diff_in_view(window, "src/server.rs"),
                "a short file's whole diff, and so its end, is on screen"
            );
            assert!(
                !end_of_diff_in_view(window, "src/client.rs"),
                "the other file's end is gone with it"
            );
            window.press("]", cx);
            window.render_frame(cx);
            assert!(
                !end_of_diff_in_view(window, "zz/bulk.txt"),
                "a long file's end is not in view at its top"
            );
            read_in_the_diff(window, cx);
            window.press("end", cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(
                end_of_diff_in_view(window, "zz/bulk.txt"),
                "and is once the diff is scrolled to it"
            );
        })
        .expect("find the end of each diff");
    }
}

mod under_the_header {
    use super::*;

    const PATH: &str = "src/deep.rs";

    /// Two files of sixty lines, each edited only at its thirtieth.
    fn deep_changes() -> Kinds {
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
        let text = |edited: bool| -> Vec<u8> {
            (1..=60)
                .map(|line| match line {
                    30 if edited => "line 30 edited\n".to_owned(),
                    line => format!("line {line}\n"),
                })
                .collect::<String>()
                .into_bytes()
        };
        let mut parent = None;
        for (branch, edited) in [("main", false), ("topic", true)] {
            let files = [PATH, "src/other.rs"].map(|path| (path, text(edited), 0o100_644));
            let tree = tree(&repository, &files);
            let parents: Vec<git2::Commit> = parent
                .iter()
                .map(|id| repository.find_commit(*id).expect("the parent"))
                .collect();
            let commit = repository
                .commit(
                    Some(&format!("refs/heads/{branch}")),
                    &signature,
                    &signature,
                    branch,
                    &tree,
                    &parents.iter().collect::<Vec<_>>(),
                )
                .expect("a commit");
            parent = Some(commit);
        }
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("populate the working tree");
        Kinds {
            dir,
            topic_tip: parent.expect("the topic's tip"),
        }
    }

    fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..6 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
    }

    fn open_review(cx: &mut TestAppContext, fixture: &Kinds) -> AnyWindowHandle {
        let handle = review_branches(cx, fixture, "main", "topic");
        settle_until(cx, handle, |window, _| {
            line_top(window, "line 30 edited").is_some()
        });
        settle_frames(cx, handle);
        handle
    }

    /// How far the line is below the words of the header over the diff.
    fn below_the_header(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        line: &str,
    ) -> gpui_kit::Pixels {
        cx.update_window(handle, |_, window, _| {
            let path = gpui_kit::ElementId::Name(format!("proofread-file-path/{PATH}").into());
            // The file's own header may be drawn as well, above the pinned copy.
            let header = window
                .elements()
                .iter()
                .filter(|element| element.path().last() == Some(&path))
                .map(|element| element.bounds().bottom())
                .max()
                .expect("the header over the diff");
            let top = line_top(window, line).unwrap_or_else(|| panic!("`{line}` is drawn"));
            top - header
        })
        .expect("measure")
    }

    /// Scrolls until the header covers half of the edited line.
    fn cover_the_line(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        let below = below_the_header(cx, handle, "line 30 edited");
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), -(below + px(6.)))),
                cx,
            );
        })
        .expect("scroll the diff");
        settle_frames(cx, handle);
        let below = below_the_header(cx, handle, "line 30 edited");
        assert!(below < px(0.), "the line is under the header: {below:?}");
    }

    fn assert_editor_under_its_line(cx: &mut TestAppContext, handle: AnyWindowHandle, when: &str) {
        let below = below_the_header(cx, handle, "line 30 edited");
        assert!(below >= px(0.), "{when}: the line is covered: {below:?}");
        cx.update_window(handle, |_, window, _| {
            let editor = window.find("proofread-composer").bounds();
            let line = line_top(window, "line 30 edited").expect("the line");
            assert!(
                editor.top() > line && editor.bottom() <= window.viewport_size().height,
                "{when}: the whole editor is under its line: {editor:?}, the line at {line:?}"
            );
        })
        .expect("measure the editor");
    }

    #[gpui_kit::test]
    fn a_review_opens_on_its_first_change_and_the_editor_opens_under_it(cx: &mut TestAppContext) {
        let fixture = deep_changes();
        let handle = open_review(cx, &fixture);
        let below = below_the_header(cx, handle, "line 30 edited");
        assert!(below >= px(0.), "the first change is covered: {below:?}");
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-write-finding", cx);
        })
        .expect("press Finding");
        settle_frames(cx, handle);
        assert_editor_under_its_line(cx, handle, "on the first change");
    }

    #[gpui_kit::test]
    fn a_line_scrolled_under_the_header_comes_out_for_its_editor_and_for_the_arrow_keys(
        cx: &mut TestAppContext,
    ) {
        let fixture = deep_changes();
        let handle = open_review(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-write-finding", cx);
            window.render_frame(cx);
        })
        .expect("choose the line");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .expect("close the editor");
        settle_frames(cx, handle);

        cover_the_line(cx, handle);
        cx.update_window(handle, |_, window, cx| window.press("c", cx))
            .expect("write on the line");
        settle_frames(cx, handle);
        assert_editor_under_its_line(cx, handle, "after a scroll");

        cx.update_window(handle, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
            window.press("down", cx);
        })
        .expect("select the next line");
        settle_frames(cx, handle);
        cover_the_line(cx, handle);
        cx.update_window(handle, |_, window, cx| window.press("up", cx))
            .expect("select the line above");
        settle_frames(cx, handle);
        let below = below_the_header(cx, handle, "line 30 edited");
        assert!(
            below >= px(0.),
            "the selected line is not covered: {below:?}"
        );
    }
}

mod continuous_scroll {
    use super::*;
    use gpui_kit::ScrollDelta;

    fn listed_paths(window: &Window) -> Vec<String> {
        file_rows(window)
            .into_iter()
            .filter_map(|label| label.split_once(": ").map(|(_, path)| path.to_owned()))
            .collect()
    }

    fn selected_path(window: &Window) -> Option<String> {
        selected_row(window)
            .and_then(|label| label.split_once(": ").map(|(_, path)| path.to_owned()))
    }

    fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
    }

    fn wheel(cx: &mut TestAppContext, handle: AnyWindowHandle, pixels: f32) {
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-pixels))),
                cx,
            );
        })
        .expect("scroll the diff");
        settle_frames(cx, handle);
    }

    #[gpui_kit::test]
    fn every_file_is_in_one_scroll_in_the_lists_order_each_under_its_own_header(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        tall(cx, handle);
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                support::is_chosen(window, "proofread-files-view-continuous")
                    && support::is_chosen(window, "proofread-diff-layout-unified"),
                "one scroll, unified, until the reviewer chooses otherwise"
            );
            let order = listed_paths(window);
            assert_eq!(order.len(), 9);
            let mut painted: Vec<(String, gpui_kit::Pixels)> = order
                .iter()
                .filter_map(|path| try_diff_header_top(window, path).map(|top| (path.clone(), top)))
                .collect();
            assert!(
                painted.len() >= 4,
                "several files share the screen: {painted:?}"
            );
            let by_position = painted.clone();
            painted.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
            assert_eq!(painted, by_position, "the headers follow the list's order");
            let first = order
                .iter()
                .position(|path| path == &painted[0].0)
                .expect("a listed file");
            for (offset, (path, _)) in painted.iter().enumerate() {
                assert_eq!(
                    path,
                    &order[first + offset],
                    "no file is skipped in the scroll"
                );
            }
            assert_eq!(
                label_of(window, "proofread-file-path/docs/guide.txt").as_deref(),
                Some("guide.txt \u{2192} docs/guide.txt"),
                "a rename names the path it came from"
            );
            assert_eq!(
                label_of(window, "proofread-file-banner/docs/guide.txt").as_deref(),
                Some("Renamed from guide.txt, no content change: docs/guide.txt")
            );
            assert_eq!(
                label_of(window, "proofread-file-counts/src/lib.rs").as_deref(),
                Some("1 lines added, 0 removed")
            );
            for part in ["change", "next-change", "previous-change"] {
                assert!(
                    window
                        .try_find(format!("proofread-file-{part}/src/lib.rs"))
                        .is_none()
                );
            }
        })
        .expect("read the headers");
    }

    #[gpui_kit::test]
    fn choosing_a_file_brings_it_to_the_top_and_the_list_follows_the_scroll(
        cx: &mut TestAppContext,
    ) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        pick_file(cx, handle, "src/server.rs");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let body = window.find("diff-body").bounds();
            let header = diff_header_top(window, "src/server.rs");
            assert!(
                (header - body.top()).abs() < px(16.),
                "the chosen file's header is at the top of the scroll: {header:?} in {body:?}"
            );
            assert_eq!(selected_path(window).as_deref(), Some("src/server.rs"));
        })
        .expect("the chosen file");

        wheel(cx, handle, 600.);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                selected_path(window).as_deref(),
                Some("zz/bulk.txt"),
                "the list's selection follows the file at the top"
            );
        })
        .expect("scrolled on");
        wheel(cx, handle, -600.);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(selected_path(window).as_deref(), Some("src/server.rs"));
        })
        .expect("scrolled back");
    }

    #[gpui_kit::test]
    fn the_last_file_reaches_the_top_and_the_space_under_it_says_what_it_is(
        cx: &mut TestAppContext,
    ) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.press("end", cx);
        })
        .expect("choose the last file");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(selected_path(window).as_deref(), Some("zz/bulk.txt"));
            let body = window.find("diff-body").bounds();
            let header = diff_header_top(window, "zz/bulk.txt");
            assert!(
                (header - body.top()).abs() < px(16.),
                "even the last file comes to the top: {header:?} in {body:?}"
            );
        })
        .expect("the last file");
        wheel(cx, handle, 20_000.);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-review-end").as_deref(),
                Some("End of the review")
            );
            assert_eq!(selected_path(window).as_deref(), Some("zz/bulk.txt"));
        })
        .expect("the end of the review");
    }

    #[gpui_kit::test]
    fn n_and_p_cross_files_and_say_so_and_brackets_move_by_file(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.press("n", cx);
            window.press("n", cx);
            window.render_frame(cx);
            assert!(change_position(window).starts_with("Change 3 of 3"));
            window.press("n", cx);
            window.render_frame(cx);
            assert_eq!(change_note(window), "Moved to the next file");
            window.press("p", cx);
            window.render_frame(cx);
            assert_eq!(change_note(window), "Moved to the previous file");
            window.press("]", cx);
            window.render_frame(cx);
            assert!(
                !change_note(window).starts_with("Moved"),
                "a step by file crosses no file boundary of changes: {}",
                change_note(window)
            );
        })
        .expect("step across files");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let selected = selected_path(window).expect("a selected file");
            let body = window.find("diff-body").bounds();
            assert!(
                window
                    .try_find(format!("proofread-file-path/{selected}"))
                    .is_some()
                    || on_screen_line(window, "line 3 edited").is_some()
                    || body.size.height > px(0.),
                "{selected}"
            );
        })
        .expect("the file after the bracket");
    }

    #[gpui_kit::test]
    fn switching_keeps_the_reviewer_on_the_same_file_and_change(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.press("n", cx);
            window.render_frame(cx);
        })
        .expect("the second change");
        settle_frames(cx, handle);
        let place = cx
            .update_window(handle, |_, window, _| {
                (
                    file_position(window),
                    change_position(window),
                    selected_row(window),
                )
            })
            .expect("where the reviewer is");
        assert!(place.1.starts_with("Change 2 of 3"), "{place:?}");
        for key in ["o", "v", "o", "v"] {
            cx.update_window(handle, |_, window, cx| window.press(key, cx))
                .expect("switch");
            settle_frames(cx, handle);
            cx.update_window(handle, |_, window, _| {
                assert_eq!(
                    (
                        file_position(window),
                        change_position(window),
                        selected_row(window)
                    ),
                    place,
                    "after `{key}` the reviewer is on the same file and change"
                );
            })
            .expect("the same place");
        }
        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx)
        })
        .expect("one file at a time");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.find("proofread-file-path/src/client.rs").visible()
                    || on_screen_line(window, "line 3 edited").is_some()
                    || on_screen_line(window, "line 11 edited").is_some(),
                "the file's own header or its second change is in view"
            );
            assert_eq!(change_position(window), place.1);
        })
        .expect("one file at a time keeps the change");
    }

    #[gpui_kit::test]
    fn a_window_too_narrow_for_split_shows_unified_and_keeps_the_choice(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        let lines = |window: &Window| {
            support::find_all_by_name(window, "line 1")
                .iter()
                .filter(|line| line.visible())
                .count()
        };
        wide_for_split(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                lines(window),
                2,
                "side by side, a context line is drawn twice"
            );
            assert_eq!(
                label_of(window, "proofread-diff-layout-note"),
                None,
                "two sides are drawn: the bar has no fallback to explain"
            );
        })
        .expect("split");
        // The list column keeps its place beside the diff, but each side of a
        // split would hold too few columns of code to read.
        cx.simulate_window_resize(handle, size(px(1000.), px(900.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-list-column").is_some(),
                "the list column is still beside the diff: no narrow bar"
            );
            assert_eq!(
                lines(window),
                1,
                "too narrow for two readable sides: unified"
            );
            assert!(
                support::is_chosen(window, "proofread-diff-layout-split"),
                "the reviewer's choice is not changed by the window"
            );
            assert_eq!(
                label_of(window, "proofread-diff-layout-note"),
                None,
                "the reason is not a row of its own"
            );
            let view = label_of(window, "proofread-diff-view-menu")
                .expect("the View button is in the bar");
            assert!(
                view.contains("Unified for now: Split needs a wider window"),
                "the View button names the mode on screen and why: {view}"
            );
        })
        .expect("too narrow for two sides");
        // A window the list column and the diff cannot share side by side.
        cx.simulate_window_resize(handle, size(px(840.), px(800.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(lines(window), 1, "too narrow for two columns: unified");
            assert!(
                support::is_chosen(window, "proofread-diff-layout-split"),
                "the reviewer's choice is not changed by the window"
            );
            assert_eq!(label_of(window, "proofread-diff-layout-note"), None);
            assert!(
                label_of(window, "proofread-diff-view-menu")
                    .is_some_and(|view| view.contains("Unified for now")),
                "still no room for two sides: the View button still says so"
            );
        })
        .expect("narrow");
        wide_for_split(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(lines(window), 2, "wide again: split, as chosen");
            assert_eq!(
                label_of(window, "proofread-diff-layout-note"),
                None,
                "the two sides come back: the note goes"
            );
        })
        .expect("wide again");
    }

    #[gpui_kit::test]
    fn a_review_of_300_files_scrolls_to_its_end_and_the_last_file_is_chosen(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds_with_bulk(291);
        let handle = review_topic(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(file_position(window), "File 1 of 300");
            window.press("end", cx);
        })
        .expect("choose the last file");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(file_position(window), "File 300 of 300");
            let last = selected_path(window).expect("the list follows to the last file");
            let body = window.find("diff-body").bounds();
            let header = diff_header_top(window, &last);
            assert!(
                (header - body.top()).abs() < px(16.),
                "the last of 300 files is at the top: {header:?} in {body:?}"
            );
        })
        .expect("the last file of 300");
        wheel(cx, handle, -3_000.);
        cx.update_window(handle, |_, window, _| {
            assert_ne!(
                file_position(window),
                "File 300 of 300",
                "the selection leaves the last file with the scroll"
            );
        })
        .expect("scrolled up");
    }
}

mod narrow_window {
    use super::*;

    const ZOOMS: [f32; 3] = [15., 18., 22.];

    fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
    }

    fn zoom(cx: &mut TestAppContext, base_font: f32) {
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(base_font))
        });
    }

    fn at_minimum(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        let minimum = cx.update(|cx| proofread::min_window_size(cx));
        cx.simulate_window_resize(handle, minimum);
        settle_frames(cx, handle);
    }

    fn press_tab(cx: &mut TestAppContext, handle: AnyWindowHandle, index: usize) {
        cx.update_window(handle, |_, window, cx| {
            support::open_list_tab(window, cx, index)
        })
        .expect("press a tab of the row");
        settle_frames(cx, handle);
    }

    fn assert_inside_the_window(window: &Window, when: &str) {
        let viewport = window.viewport_size();
        for id in [
            "proofread-titlebar",
            "proofread-workspace",
            "proofread-main-area",
            "proofread-detail-caption",
        ] {
            let Some(region) = window.try_find(id) else {
                assert_eq!(id, "proofread-detail-caption", "{when}: {id} is drawn");
                continue;
            };
            let bounds = region.bounds();
            assert!(
                bounds.left() >= px(-1.)
                    && bounds.right() <= viewport.width + px(1.)
                    && bounds.bottom() <= viewport.height + px(1.),
                "{when}: {id} lies inside the window: {bounds:?} in {viewport:?}"
            );
        }
        if let Some(header) = window.try_find("proofread-review-header") {
            assert!(
                header.bounds().right() <= viewport.width + px(1.),
                "{when}: the review header lies inside the window"
            );
        }
    }

    #[gpui_kit::test]
    fn the_column_gives_way_exactly_when_it_and_a_useful_diff_no_longer_fit(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
        for show_sidebar in [false, true] {
            if show_sidebar {
                cx.update_window(handle, |_, window, cx| window.press("ctrl-b", cx))
                    .expect("show the sidebar");
            }
            for base_font in ZOOMS {
                zoom(cx, base_font);
                let column = proofread::HISTORY_MIN_WIDTH.0;
                let useful = proofread::DIFF_USEFUL_WIDTH.0;
                let needed = base_font * (column + useful);
                for beyond in [-24., -3., 3., 24., 200.] {
                    let sidebar = if show_sidebar {
                        cx.update_window(handle, |_, window, _| {
                            window
                                .try_find("proofread-sidebar")
                                .map_or(0., |sidebar| sidebar.bounds().size.width.as_f32())
                        })
                        .expect("measure the sidebar")
                    } else {
                        0.
                    };
                    let width = (needed + sidebar + beyond)
                        .max(proofread::MIN_WINDOW_SIZE.width.0 * base_font);
                    cx.simulate_window_resize(handle, size(px(width), px(900.)));
                    settle_frames(cx, handle);
                    cx.update_window(handle, |_, window, _| {
                        let rem = window.rem_size().as_f32();
                        let sidebar = window
                            .try_find("proofread-sidebar")
                            .map_or(0., |sidebar| sidebar.bounds().size.width.as_f32());
                        let room = window.viewport_size().width.as_f32() - sidebar;
                        let when =
                            format!("at {base_font}px, {width}px wide, sidebar {show_sidebar}");
                        let diff = window.find("proofread-main-area").bounds();
                        if room >= needed {
                            let list = window
                                .try_find("proofread-list-column")
                                .unwrap_or_else(|| {
                                    panic!("{when}: room {room} of {needed}: the column is kept")
                                })
                                .bounds();
                            assert!(
                                list.size.width.as_f32() >= rem * column - 1.
                                    && diff.size.width.as_f32() >= rem * useful - 1.
                                    && list.right() <= diff.left() + px(1.),
                                "{when}: both regions fit: {list:?} beside {diff:?}"
                            );
                            assert!(
                                window.find("proofread-row-lists").bounds().right()
                                    <= diff.left() + px(1.)
                            );
                        } else {
                            assert!(
                                window.try_find("proofread-list-column").is_none(),
                                "{when}: the column gives way"
                            );
                            assert!(
                                diff.size.width.as_f32() >= room - 2.,
                                "{when}: the diff has all the room the sidebar leaves: {diff:?}"
                            );
                            assert!(window.find("proofread-row-lists").visible());
                        }
                        assert_inside_the_window(window, &when);
                    })
                    .expect("measure the regions");
                }
            }
            zoom(cx, 16.);
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("restore");
        }
        cx.update(|cx| gpui_kit::component::Theme::update(cx, |t| t.font_size = default_font));
    }

    fn file_number(window: &Window) -> usize {
        let words = file_position(window);
        words
            .strip_prefix("File ")
            .and_then(|rest| rest.split(' ').next())
            .and_then(|number| number.parse().ok())
            .unwrap_or_else(|| panic!("a file position in `{words}`"))
    }

    fn overlap(
        a: gpui_kit::Bounds<gpui_kit::Pixels>,
        b: gpui_kit::Bounds<gpui_kit::Pixels>,
    ) -> bool {
        a.left() < b.right() - px(1.)
            && b.left() < a.right() - px(1.)
            && a.top() < b.bottom() - px(1.)
            && b.top() < a.bottom() - px(1.)
    }

    #[gpui_kit::test]
    fn the_row_is_one_row_at_every_width_and_nothing_in_it_is_clipped_or_drawn_over_another(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        let one_row = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, _| {
                window.find("proofread-review-header").bounds().size.height
            })
            .expect("the row")
        };
        let height = one_row(cx);
        for width in [1440., 1000., 800.] {
            cx.simulate_window_resize(handle, gpui_kit::size(px(width), px(700.)));
            settle_frames(cx, handle);
            assert_eq!(one_row(cx), height, "at {width} px the row is one row");
        }
        let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
        for base_font in [16., 20.] {
            zoom(cx, base_font);
            at_minimum(cx, handle);
            cx.update_window(handle, |_, window, _| {
                let header = window.find("proofread-review-header").bounds();
                let controls = ["proofread-finish-review"];
                for id in controls {
                    let bounds = window.find(id).bounds();
                    assert!(
                        bounds.left() >= header.left()
                            && bounds.right() <= header.right() + px(1.)
                            && bounds.top() >= header.top()
                            && bounds.bottom() <= header.bottom() + px(1.),
                        "at {base_font}px {id} lies inside the header: {bounds:?} in {header:?}"
                    );
                    assert!(
                        bounds.size.height >= px(10.) && bounds.size.width >= px(10.),
                        "{id} keeps a size: {bounds:?}"
                    );
                }
                for (i, a) in controls.iter().enumerate() {
                    for b in &controls[i + 1..] {
                        assert!(
                            !overlap(window.find(*a).bounds(), window.find(*b).bounds()),
                            "at {base_font}px {a} is not drawn over {b}"
                        );
                    }
                }
                assert_inside_the_window(window, "the narrow header");
            })
            .expect("measure the header");
        }
        cx.update(|cx| gpui_kit::component::Theme::update(cx, |t| t.font_size = default_font));
    }

    #[gpui_kit::test]
    fn the_row_clips_nothing_with_the_sidebar_and_the_finish_panel_open(cx: &mut TestAppContext) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        cx.update_window(handle, |_, window, cx| {
            window.press("ctrl-b", cx);
            window.render_frame(cx);
            window.press("s", cx);
            window.render_frame(cx);
        })
        .expect("show the sidebar and open the Finish panel");
        let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
        for base_font in [16., 20.] {
            zoom(cx, base_font);
            cx.simulate_window_resize(handle, gpui_kit::size(px(90. * base_font + 20.), px(700.)));
            settle_frames(cx, handle);
            cx.update_window(handle, |_, window, _| {
                assert!(
                    window.try_find("proofread-finish").is_some(),
                    "Finish is open"
                );
                assert!(
                    window
                        .try_find("proofread-sidebar")
                        .is_some_and(|bar| bar.visible()),
                    "the sidebar is shown"
                );
                let header = window.find("proofread-review-header").bounds();
                let controls = [
                    "proofread-diff-view-menu",
                    "proofread-write-finding",
                    "proofread-finish-done",
                ];
                for id in controls {
                    let bounds = window.find(id).bounds();
                    assert!(
                        bounds.left() >= header.left() - px(1.)
                            && bounds.right() <= header.right() + px(1.)
                            && bounds.top() >= header.top() - px(1.)
                            && bounds.bottom() <= header.bottom() + px(1.),
                        "at {base_font}px {id} lies inside the header: {bounds:?} in {header:?}"
                    );
                }
                for (i, a) in controls.iter().enumerate() {
                    for b in &controls[i + 1..] {
                        assert!(
                            !overlap(window.find(*a).bounds(), window.find(*b).bounds()),
                            "at {base_font}px {a} is not drawn over {b}"
                        );
                    }
                }
            })
            .expect("measure the header");
        }
        cx.update(|cx| gpui_kit::component::Theme::update(cx, |t| t.font_size = default_font));
    }

    #[gpui_kit::test]
    fn ctrl_g_goes_to_a_file_by_name_and_the_row_says_which_it_is(cx: &mut TestAppContext) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        at_minimum(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(file_position(window), "File 1 of 9");
            window.press("ctrl-g", cx);
            window.render_frame(cx);
            assert!(
                support::picker_input(window).is_some(),
                "Ctrl+G opens the files"
            );
            window.input("guide", cx);
            window.render_frame(cx);
            window.press("enter", cx);
        })
        .expect("choose a file");
        settle_until(cx, handle, |window, _| {
            support::picker_input(window).is_none() && file_position(window) != "File 1 of 9"
        });
    }

    #[gpui_kit::test]
    fn a_tab_of_the_row_opens_its_list_over_the_diff_and_closes_it_again(cx: &mut TestAppContext) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        at_minimum(cx, handle);
        let open_list = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, _| {
                window
                    .try_find("proofread-list-column")
                    .map(|list| list.bounds())
            })
            .expect("look")
        };
        assert_eq!(open_list(cx), None);
        press_tab(cx, handle, 0);
        let list = open_list(cx).expect("Files opens the files");
        cx.update_window(handle, |_, window, _| {
            let tabs = window.find("proofread-row-lists").bounds();
            assert!(
                tabs.bottom() <= list.top() + px(1.) && tabs.left() >= list.left(),
                "the list hangs under its tabs, which stay in reach: {tabs:?} over {list:?}"
            );
            assert_eq!(window.find("proofread-list-column").focused(), Some(true));
        })
        .expect("the open list");
        press_tab(cx, handle, 1);
        assert!(open_list(cx).is_some(), "another tab shows its list");
        press_tab(cx, handle, 1);
        assert_eq!(open_list(cx), None, "the same tab closes it");

        press_tab(cx, handle, 0);
        let list = open_list(cx).expect("open again");
        let before = cx
            .update_window(handle, |_, window, cx| {
                let beside = gpui_kit::point(list.right() + px(40.), list.center().y);
                let before = label_of(window, "proofread-selected-line");
                window.pointer_down(beside, gpui_kit::MouseButton::Left, cx);
                window.pointer_up(beside, gpui_kit::MouseButton::Left, cx);
                before
            })
            .expect("press beside the list");
        settle_frames(cx, handle);
        assert_eq!(open_list(cx), None, "a press beside it closes it");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-selected-line"),
                before,
                "and selects nothing in the diff"
            );
            assert_eq!(window.find("proofread-main-area").focused(), Some(true));
        })
        .expect("back in the diff");
    }

    #[gpui_kit::test]
    fn every_control_of_the_row_is_in_reach_in_a_small_window_zoomed_to_150_percent(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
        for (base_font, width, height) in [(1., 728., 462.), (1., 640., 480.), (1.5, 728., 462.)] {
            zoom(cx, default_font.as_f32() * base_font);
            cx.simulate_window_resize(handle, size(px(width), px(height)));
            settle_frames(cx, handle);
            let when = format!("at {width}x{height}, zoomed {base_font}");
            let view_in_row = cx
                .update_window(handle, |_, window, _| {
                    let viewport = window.viewport_size();
                    let view = window.try_find("proofread-diff-view-menu");
                    let mut drawn = vec![
                        window.find("proofread-list-more"),
                        window.find("proofread-write-finding"),
                        window.find("proofread-finish-review"),
                    ];
                    drawn.extend(view.clone());
                    for (i, control) in drawn.iter().enumerate() {
                        let bounds = control.bounds();
                        assert!(
                            control.visible()
                                && bounds.left() >= px(0.)
                                && bounds.right() <= viewport.width,
                            "{when}: {:?} is in the window: {bounds:?}",
                            control.label()
                        );
                        for other in &drawn[i + 1..] {
                            assert!(
                                !overlap(bounds, other.bounds()),
                                "{when}: {:?} is not drawn over {:?}",
                                control.label(),
                                other.label()
                            );
                        }
                    }
                    for tab in 0..3usize {
                        let bounds = window.within("proofread-list-tabs").find(tab).bounds();
                        assert!(
                            bounds.left() >= px(0.) && bounds.right() <= drawn[0].bounds().left(),
                            "{when}: tab {tab} is whole, before the menu: {bounds:?}"
                        );
                    }
                    view.is_some()
                })
                .expect("measure the row");
            cx.update_window(handle, |_, window, cx| {
                window.click("proofread-list-more", cx);
                window.render_frame(cx);
                let offered = window
                    .find_all_by_label("Hide whitespace changes")
                    .iter()
                    .any(|entry| entry.visible());
                assert_ne!(
                    offered, view_in_row,
                    "{when}: what View holds is in the row or in the menu"
                );
                window.press("escape", cx);
                window.render_frame(cx);
            })
            .expect("open the menu");
            settle_frames(cx, handle);
        }
        zoom(cx, default_font.as_f32());
    }

    #[gpui_kit::test]
    fn the_lists_menu_holds_the_plugin_runs_and_the_branch_details(cx: &mut TestAppContext) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        at_minimum(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-list-more", cx);
            window.render_frame(cx);
            assert!(
                window
                    .find_all_by_label("Plugin runs")
                    .iter()
                    .any(|entry| entry.visible()),
                "the list that has no tab of its own"
            );
            assert!(
                window
                    .find_all_by_role(Role::MenuItem)
                    .iter()
                    .filter_map(|entry| entry.label())
                    .any(|label| label.starts_with("Target main: ")),
                "the branch details are whole in the menu"
            );
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("the lists' menu");
        press_tab(cx, handle, 2);
        cx.update_window(handle, |_, window, cx| {
            assert!(window.find("proofread-branch-commits").visible());
            assert!(window.find("proofread-list-column").visible());
            window.press("escape", cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(
                window.try_find("proofread-branch-commits").is_none(),
                "Esc closes the list"
            );
            assert_eq!(
                window.find("proofread-main-area").focused(),
                Some(true),
                "and the keyboard is with the diff"
            );
        })
        .expect("Commits over the diff");
    }

    #[gpui_kit::test]
    fn the_overflow_menu_also_holds_the_follow_control_and_the_diffs_totals(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        let wide = cx
            .update_window(handle, |_, window, _| {
                label_of(window, "proofread-diff-totals").expect("the totals in a wide window")
            })
            .expect("the totals");
        assert!(wide.contains("changed"), "{wide}");
        at_minimum(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window.try_find("proofread-diff-totals").is_none(),
                "the bar has no room for them"
            );
            window.click("proofread-list-more", cx);
            window.render_frame(cx);
            let items: Vec<String> = window
                .find_all_by_role(Role::MenuItem)
                .iter()
                .filter(|entry| entry.visible())
                .filter_map(|entry| entry.label().map(str::to_owned))
                .collect();
            assert!(
                items.iter().any(|label| {
                    label.starts_with('+') && label.contains('\u{2212}') && label.contains(" files")
                }),
                "the totals, as `+x \u{2212}y \u{b7} n files`, in {items:?}"
            );
            let follow = items
                .iter()
                .find(|label| label.starts_with("Follow this file"))
                .unwrap_or_else(|| panic!("the follow control in {items:?}"));
            assert!(
                follow.contains("A branch review has no commit to follow a file through."),
                "where a file cannot be followed the entry says why: {follow}"
            );
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("the overflow menu");
    }

    fn write_file_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.press("shift-c", cx);
            window.render_frame(cx);
            window.input(words, cx);
            window.render_frame(cx);
            window.press("ctrl-enter", cx);
            window.render_frame(cx);
        })
        .expect("write a finding");
        settle_frames(cx, handle);
    }

    #[gpui_kit::test]
    fn the_findings_button_counts_opens_the_list_over_the_diff_and_choosing_closes_and_scrolls(
        cx: &mut TestAppContext,
    ) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        at_minimum(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(support::list_tab(window, 1), "Findings · 0");
        })
        .expect("no findings yet");
        write_file_finding(cx, handle, "Rename this module.");
        cx.update_window(handle, |_, window, cx| {
            for _ in 0..3 {
                window.press("]", cx);
                window.render_frame(cx);
            }
        })
        .expect("move on");
        let before = cx
            .update_window(handle, |_, window, _| {
                assert_eq!(
                    support::list_tab(window, 1),
                    "Findings · 1",
                    "the count is on the button"
                );
                file_number(window)
            })
            .expect("the count");
        press_tab(cx, handle, 1);
        cx.update_window(handle, |_, window, _| {
            let rows = support::finding_rows(window);
            assert_eq!(
                rows.len(),
                1,
                "the list over the diff holds the finding: {rows:?}"
            );
            assert!(rows[0].1.contains("Rename this module."), "{rows:?}");
            let list = window.find("proofread-list-column").bounds();
            assert!(
                list.right() <= window.viewport_size().width && list.size.width > px(100.),
                "the list is on screen: {list:?}"
            );
        })
        .expect("the list is open");
        cx.update_window(handle, |_, window, cx| {
            let row = window
                .find_all_by_role(Role::ListItem)
                .into_iter()
                .find(|row| row.visible() && row.label().is_some_and(|l| l.contains("Rename this")))
                .expect("the finding's row");
            click_element(window, &row, cx);
            window.render_frame(cx);
        })
        .expect("choose the finding");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-findings-tab").is_none(),
                "choosing closed the list"
            );
            assert_eq!(window.find("proofread-main-area").focused(), Some(true));
            assert_ne!(
                file_number(window),
                before,
                "the diff went to the finding's file"
            );
            assert_eq!(file_number(window), 1);
        })
        .expect("scrolled to the finding");
    }

    #[gpui_kit::test]
    fn a_list_over_the_diff_takes_the_keyboard_and_escape_gives_it_back(cx: &mut TestAppContext) {
        let fixture = kinds();
        let handle = review_topic(cx, &fixture);
        at_minimum(cx, handle);
        press_tab(cx, handle, 1);
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                window.find("proofread-list-column").focused(),
                Some(true),
                "the list has the keyboard"
            );
            window.within("proofread-list-tabs").click(0, cx);
            window.render_frame(cx);
        })
        .expect("the list has the keyboard");
        settle_frames(cx, handle);
        let first = cx
            .update_window(handle, |_, window, cx| {
                let first = file_number(window);
                window.press("down", cx);
                window.render_frame(cx);
                assert_eq!(
                    file_number(window),
                    first + 1,
                    "Down steps the files in the list"
                );
                first
            })
            .expect("step in the list");
        cx.update_window(handle, |_, window, cx| {
            window.press("]", cx);
            window.render_frame(cx);
            assert_eq!(file_number(window), first + 2);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .expect("Enter");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-list-column").is_none(),
                "Enter closes the list"
            );
            assert_eq!(window.find("proofread-main-area").focused(), Some(true));
        })
        .expect("in the diff");
        press_tab(cx, handle, 1);
        cx.update_window(handle, |_, window, cx| {
            assert!(window.find("proofread-list-column").visible());
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("Escape");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-list-column").is_none(),
                "Esc closes the list"
            );
            assert_eq!(window.find("proofread-main-area").focused(), Some(true));
        })
        .expect("back in the diff");
    }

    #[gpui_kit::test]
    fn every_single_key_does_the_same_in_a_narrow_window(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        at_minimum(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            support::focus_main_area(window, cx);
            let total = change_position(window);
            assert!(total.starts_with("Change 1 of"), "{total}");
            window.press("n", cx);
            window.render_frame(cx);
            let second = change_position(window);
            window.press("p", cx);
            window.render_frame(cx);
            assert_ne!(second, change_position(window), "n and p step the changes");
            let file = file_number(window);
            window.press("]", cx);
            window.render_frame(cx);
            assert_eq!(file_number(window), file + 1, "] steps to the next file");
            window.press("[", cx);
            window.render_frame(cx);
            assert_eq!(file_number(window), file, "[ steps back");
            window.press("r", cx);
            window.render_frame(cx);
            assert_eq!(file_number(window), file + 1, "r goes to the next file");
            window.press("[", cx);
            window.render_frame(cx);
            assert_eq!(marked_files(window), 1, "r marked the file it left");
            window.press("u", cx);
            window.render_frame(cx);
            assert_eq!(marked_files(window), 0, "u took the mark away");
        })
        .expect("n p [ ] r u");
        cx.update_window(handle, |_, window, cx| {
            let number = window
                .find_all_by_label("Select Modified line 3")
                .into_iter()
                .find(|element| element.visible())
                .expect("the line number of a changed line");
            let center = number.bounds().center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
            window.render_frame(cx);
            window.press("c", cx);
            window.render_frame(cx);
            assert!(
                window
                    .find_all_by_role(Role::MultilineTextInput)
                    .iter()
                    .any(|input| input.label() == Some("Finding text")),
                "c opens the composer"
            );
            window.input("A note on the line.", cx);
            window.press("ctrl-enter", cx);
            window.render_frame(cx);
        })
        .expect("c");
        let written_on = cx
            .update_window(handle, |_, window, _| file_number(window))
            .expect("the file");
        write_file_finding(cx, handle, "A note on the file.");
        cx.update_window(handle, |_, window, cx| {
            window.press("]", cx);
            window.press("f", cx);
            window.render_frame(cx);
            window.press("f", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("proofread-list-column").is_none(),
                "f needs no list"
            );
            assert_eq!(file_number(window), written_on, "f goes to the finding");
        })
        .expect("f");
        settle_frames(cx, handle);
        // Out from under the header pinned over the top of the diff.
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(60.))),
                cx,
            );
        })
        .expect("scroll up");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            let number = window
                .find_all_by_label("Select Modified line 3")
                .into_iter()
                .find(|element| element.visible())
                .expect("the changed line's number");
            let center = number.bounds().center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
            window.render_frame(cx);
            window.press("e", cx);
            window.render_frame(cx);
            assert!(
                window
                    .find_all_by_role(Role::MultilineTextInput)
                    .iter()
                    .any(|input| input.value() == Some("A note on the line.")),
                "e edits the finding on the selected line"
            );
            window.press("escape", cx);
            window.render_frame(cx);
            window.press("o", cx);
            window.render_frame(cx);
            window.press("v", cx);
            window.render_frame(cx);
        })
        .expect("f e o v");
        cx.update_window(handle, |_, window, cx| {
            window.press("s", cx);
            window.render_frame(cx);
        })
        .expect("s");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window.find("proofread-finish").visible(),
                "s opens Finish review"
            );
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("Esc");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert!(window.try_find("proofread-finish").is_none());
            window.press("ctrl-k", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("proofread-picker").is_some(),
                "Ctrl+K opens the palette"
            );
            window.press("escape", cx);
            window.render_frame(cx);
            window.press("ctrl-b", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("proofread-sidebar").is_some(),
                "Ctrl+B shows the sidebar"
            );
            window.press("ctrl-b", cx);
            window.render_frame(cx);
        })
        .expect("chords");
    }

    #[gpui_kit::test]
    fn the_narrow_window_draws_unified_and_the_split_comes_back_when_it_widens(
        cx: &mut TestAppContext,
    ) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        let lines = |window: &Window| {
            support::find_all_by_name(window, "line 1")
                .iter()
                .filter(|line| line.visible())
                .count()
        };
        wide_for_split(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                lines(window),
                2,
                "side by side, a context line is drawn twice"
            );
        })
        .expect("split");
        at_minimum(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                lines(window),
                1,
                "narrow: unified, even where two columns would fit"
            );
            assert_eq!(label_of(window, "proofread-diff-layout-note"), None);
        })
        .expect("narrow");
        cx.update_window(handle, |_, window, cx| {
            window.press("v", cx);
            window.render_frame(cx);
            assert_eq!(lines(window), 1, "still unified");
            window.press("v", cx);
            window.render_frame(cx);
        })
        .expect("v");
        wide_for_split(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(lines(window), 2, "wide again: split, as chosen");
        })
        .expect("wide again");
    }

    /// Where the diff draws a fragment of code: the left edge of its text and
    /// the vertical centre of the row it sits on. A fragment is named by the
    /// words it shows, as the Kit names a diff line.
    fn fragment(window: &Window, words: &str) -> (gpui_kit::Pixels, gpui_kit::Pixels) {
        let body = window.find("proofread-comparison-region").bounds();
        let line = support::find_all_by_name(window, words)
            .into_iter()
            .find(|line| {
                let bounds = line.bounds();
                line.visible()
                    && line.role() == Some(Role::Label)
                    && bounds.top() >= body.top()
                    && bounds.bottom() <= body.bottom()
            })
            .unwrap_or_else(|| panic!("the diff draws `{words}` on screen"));
        (line.bounds().left(), line.bounds().center().y)
    }

    #[gpui_kit::test]
    fn split_draws_the_old_and_new_fragments_in_columns_of_their_own(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.simulate_window_resize(handle, size(px(1260.), px(675.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window.try_find("proofread-list-column").is_some(),
                "the file list keeps its column, so this is the diff's own width"
            );
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                support::find_all_by_name(window, "line 1")
                    .iter()
                    .filter(|line| line.visible())
                    .count(),
                2,
                "Continuous and Split: a context line is drawn on each side"
            );
            assert_two_columns(window, "Continuous");
            assert_eq!(
                label_of(window, "proofread-diff-layout-note"),
                None,
                "both sides are drawn: the bar has no fallback to explain"
            );
        })
        .expect("continuous and split");
        cx.update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx)
        })
        .expect("one file at a time");
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_two_columns(window, "Single file");
        })
        .expect("single file and split");
        cx.update_window(handle, |_, window, cx| {
            support::choose_reading(window, cx, "proofread-diff-layout-unified");
            window.render_frame(cx);
            window.render_frame(cx);
            let rem = window.rem_size();
            let (old_left, old_row) = fragment(window, "line 3");
            let (new_left, new_row) = fragment(window, "line 3 edited");
            assert!(
                (new_left - old_left).abs() <= px(1.),
                "Unified: both fragments keep one column's left edge: {old_left:?} then \
                 {new_left:?}"
            );
            assert!(
                new_row - old_row >= rem,
                "Unified: the added line is drawn under the removed one: {old_row:?} then \
                 {new_row:?}"
            );
        })
        .expect("unified");
    }

    #[gpui_kit::test]
    fn the_finish_panel_takes_the_split_and_gives_it_back(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        wide_for_split(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            window.render_frame(cx);
            window.render_frame(cx);
            assert_two_columns(window, "the panel closed");
        })
        .expect("split");
        cx.update_window(handle, |_, window, cx| window.press("s", cx))
            .expect("open Finish review");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finish").is_some()
        });
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let rem = window.rem_size();
            let pane = window.find("proofread-main-area").bounds();
            assert!(
                pane.size.width < px(1260.),
                "the panel has taken its width from the reader: {pane:?}"
            );
            let (old_left, old_row) = fragment(window, "line 3");
            let (new_left, new_row) = fragment(window, "line 3 edited");
            assert!(
                (new_left - old_left).abs() <= px(1.),
                "no room for two sides beside the panel: one column, not two cramped ones: \
                 {old_left:?} then {new_left:?}"
            );
            assert!(
                new_row - old_row >= rem,
                "and the added line is drawn under the removed one: {old_row:?} then {new_row:?}"
            );
            assert_eq!(label_of(window, "proofread-diff-layout-note"), None);
            assert!(
                label_of(window, "proofread-diff-view-menu")
                    .is_some_and(|view| view.contains("Unified for now")),
                "the View button says which mode is drawn while Split is chosen"
            );
        })
        .expect("the panel's width");
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .expect("close Finish review");
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-finish").is_none()
        });
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_two_columns(window, "the panel closed again");
            assert_eq!(
                label_of(window, "proofread-diff-layout-note"),
                None,
                "the two sides are back: the note goes"
            );
        })
        .expect("the two sides are back");
    }

    #[gpui_kit::test]
    fn an_added_file_read_alone_has_the_full_width_while_split_is_chosen(cx: &mut TestAppContext) {
        let fixture = reader_repo();
        let handle = review_reader_repo(cx, &fixture);
        cx.simulate_window_resize(handle, size(px(1260.), px(675.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            support::choose_reading(window, cx, "proofread-files-view-single");
        })
        .expect("choose Split and Single file");
        cx.run_until_parked();
        pick_file(cx, handle, "zz/bulk.txt");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let body = window.find("proofread-comparison-region").bounds();
            let (left, _) = fragment(window, "bulk 1");
            assert!(
                left < body.left() + body.size.width * 0.25,
                "the added lines start at the left of the diff: {left:?} in {body:?}"
            );
            assert!(support::is_chosen(window, "proofread-diff-layout-split"));
            assert_eq!(
                label_of(window, "proofread-diff-layout-note"),
                None,
                "a wider window would change nothing, so none is asked for"
            );
        })
        .expect("read the added file");
        cx.simulate_window_resize(handle, size(px(900.), px(675.)));
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(label_of(window, "proofread-diff-layout-note"), None);
        })
        .expect("read it in a narrow window");
        cx.simulate_window_resize(handle, size(px(1260.), px(675.)));
        settle_frames(cx, handle);
        pick_file(cx, handle, "src/client.rs");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert_two_columns(window, "a file of two sides after it");
        })
        .expect("read the edited file");
    }

    fn assert_two_columns(window: &Window, when: &str) {
        let rem = window.rem_size();
        let (old_left, old_row) = fragment(window, "line 3");
        let (new_left, new_row) = fragment(window, "line 3 edited");
        assert!(
            new_left - old_left >= rem * 10.,
            "{when}: the modified fragment is drawn in the column beside the original, not \
             under it: the original starts at {old_left:?} and the modified at {new_left:?}"
        );
        assert!(
            (old_row - new_row).abs() <= rem,
            "{when}: the two sides of a replacement share a row: {old_row:?} and {new_row:?}"
        );
    }
}

fn marked_files(window: &gpui_kit::Window) -> usize {
    window
        .find_all_by_label("Reviewed")
        .iter()
        .filter(|control| control.checked() == Some(true))
        .count()
}

#[gpui_kit::test]
fn the_palette_lists_the_review_commands_first_while_a_review_is_open(cx: &mut TestAppContext) {
    let fixture = reader_repo();
    let handle = review_reader_repo(cx, &fixture);
    let first_rows = |window: &mut Window, cx: &mut gpui_kit::App| {
        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let mut rows: Vec<_> = window
            .elements()
            .into_iter()
            .filter_map(|element| {
                let id = match element.path().last()? {
                    gpui_kit::ElementId::Name(name) => {
                        name.strip_prefix("proofread-command/")?.to_owned()
                    }
                    _ => return None,
                };
                Some((element.bounds().top(), id))
            })
            .collect();
        rows.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("a position"));
        rows.into_iter()
            .map(|(_, id)| id)
            .take(5)
            .collect::<Vec<_>>()
    };
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            first_rows(window, cx),
            [
                "write-line-finding",
                "write-file-finding",
                "write-comparison-finding",
                "mark-reviewed",
                "unreview",
            ]
        );
        window.press("escape", cx);
    })
    .expect("the palette in a review");
}
