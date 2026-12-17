//! What a checkout has not committed: its row in the graph, the one in the
//! sidebar, and reading it, through the production workspace.

use std::path::Path;

use crate::support;
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

const STAGED: &str = "proofread-uncommitted-side/staged";
const UNSTAGED: &str = "proofread-uncommitted-side/unstaged";
const STATUS: &str = "proofread-uncommitted-status";
const UPDATE: &str = "proofread-uncommitted-update";

struct Fixture {
    dir: tempfile::TempDir,
    repository: git2::Repository,
}

impl Fixture {
    /// `main` with two commits and nothing uncommitted.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        let fixture = Self { dir, repository };
        fixture.write("notes.txt", "alpha\n");
        fixture.commit("Open the workspace");
        fixture.write("notes.txt", "alpha\nbeta\n");
        fixture.commit("Add a line");
        fixture
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.path().join(path), text).expect("a fixture file");
    }

    fn stage(&self, path: &str) {
        let mut index = self.repository.index().expect("an index");
        index.add_path(Path::new(path)).expect("stage a file");
        index.write().expect("write the index");
    }

    fn commit(&self, message: &str) -> git2::Oid {
        self.stage("notes.txt");
        let mut index = self.repository.index().expect("an index");
        let tree = index.write_tree().expect("a tree");
        let tree = self.repository.find_tree(tree).expect("the tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let parent = self
            .repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parent.iter().collect::<Vec<_>>(),
            )
            .expect("a commit")
    }

    /// A staged line, then another one that is not, in one file.
    fn change_both(&self) {
        self.write("notes.txt", "alpha\nbeta\nstaged line\n");
        self.stage("notes.txt");
        self.write("notes.txt", "alpha\nbeta\nstaged line\nunstaged line\n");
    }
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("render the window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let rows = cx
        .update_window(handle, |_, window, _| labels(window))
        .expect("the window");
    panic!("not reached within 30 s: {what}; rows: {rows:?}");
}

fn rows(window: &Window) -> Vec<ElementSnapshot> {
    window.find_all_by_role(Role::ListItem)
}

fn labels(window: &Window) -> Vec<String> {
    rows(window)
        .iter()
        .map(|row| row.label().unwrap_or_default().to_owned())
        .collect()
}

fn open(cx: &mut TestAppContext, path: &Path) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(path.to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    handle
}

/// Press the row whose label starts with `label`.
fn click_row(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
    cx.update_window(handle, |_, window, cx| {
        let center = rows(window)
            .iter()
            .find(|row| row.label().is_some_and(|found| found.starts_with(label)))
            .unwrap_or_else(|| panic!("{label} is a row: {:?}", labels(window)))
            .bounds()
            .center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
    })
    .expect("press a row");
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .expect("press a control");
}

fn shows(window: &Window, text: &str) -> bool {
    support::find_all_by_name(window, text)
        .iter()
        .any(|element| element.visible())
}

fn tick(cx: &mut TestAppContext) {
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(6));
}

#[gpui_kit::test]
fn a_dirty_checkout_is_a_row_above_its_commit_and_opens_both_sides(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.change_both();
    let index = std::fs::read(fixture.path().join(".git/index")).expect("the index");
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
    cx.update_window(handle, |_, window, _| {
        let labels = labels(window);
        assert_eq!(labels[0], "Uncommitted changes · 1 staged · 1 unstaged");
        assert!(labels[1].contains("Add a line"), "{labels:?}");
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Add a line"),
            "opening a repository still shows its newest commit"
        );
    })
    .expect("the history");

    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the staged side", |window| {
        shows(window, "staged line") && window.find(STAGED).selected() == Some(true)
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            !shows(window, "unstaged line"),
            "what is not staged is not in the staged side"
        );
        assert!(window.try_find("proofread-commit-subject").is_none());
        assert!(window.try_find("proofread-finding-menu").is_none());
        assert!(shows(window, "End of the uncommitted changes"));
    })
    .expect("the staged side");

    click(cx, handle, UNSTAGED);
    settle_until(cx, handle, "the unstaged side", |window| {
        shows(window, "unstaged line") && window.find(UNSTAGED).selected() == Some(true)
    });
    assert_eq!(
        std::fs::read(fixture.path().join(".git/index")).expect("the index"),
        index,
        "reading writes nothing"
    );
}

#[gpui_kit::test]
fn a_clean_checkout_has_no_row_until_a_file_changes(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the commits", |window| rows(window).len() == 2);
    fixture.write("new.txt", "untracked\n");
    tick(cx);
    settle_until(cx, handle, "the row", |window| {
        labels(window)
            .first()
            .is_some_and(|row| row == "Uncommitted changes · 1 unstaged")
    });
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the untracked file", |window| {
        shows(window, "untracked")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(window.find(UNSTAGED).selected(), Some(true));
        assert!(
            window.find(STAGED).disabled() == Some(true),
            "nothing is staged"
        );
    })
    .expect("the unstaged side");
}

#[gpui_kit::test]
fn what_is_read_stays_until_it_is_updated(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.write("notes.txt", "alpha\nbeta\nfirst edit\n");
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the edit", |window| shows(window, "first edit"));
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find(STATUS).is_none(), "nothing changed yet");
    })
    .expect("an up-to-date header");

    fixture.write("notes.txt", "alpha\nbeta\nsecond, longer edit\n");
    tick(cx);
    settle_until(cx, handle, "the notice", |window| {
        window.try_find(UPDATE).is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            shows(window, "first edit"),
            "the diff does not move by itself"
        );
    })
    .expect("the diff as it was read");

    click(cx, handle, UPDATE);
    settle_until(cx, handle, "the new edit", |window| {
        shows(window, "second, longer edit") && window.try_find(UPDATE).is_none()
    });

    // Committing all of it leaves the diff to be read, and takes the row away.
    fixture.commit("Keep the edit");
    tick(cx);
    settle_until(cx, handle, "nothing left", |window| {
        window
            .try_find(STATUS)
            .is_some_and(|status| status.label() == Some("Nothing is uncommitted here any more"))
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find(UPDATE).is_none(),
            "there is nothing to read"
        );
        assert!(shows(window, "second, longer edit"));
        assert!(
            labels(window)
                .iter()
                .all(|row| !row.starts_with("Uncommitted")),
            "{:?}",
            labels(window)
        );
    })
    .expect("the diff that was read");
}

#[gpui_kit::test]
fn another_worktrees_changes_stand_on_its_own_commit(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let root = fixture
        .repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .and_then(|head| head.parent(0))
        .expect("the first commit");
    fixture
        .repository
        .branch("side", &root, false)
        .expect("a branch");
    let reference = fixture
        .repository
        .find_reference("refs/heads/side")
        .expect("the branch");
    let elsewhere = tempfile::tempdir().expect("a temporary directory");
    let linked = elsewhere.path().join("side-tree");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    fixture
        .repository
        .worktree("side-tree", &linked, Some(&options))
        .expect("a linked worktree");
    std::fs::write(linked.join("notes.txt"), "alpha\nin the side tree\n").expect("an edit");
    fixture.write("notes.txt", "alpha\nbeta\nin the main tree\n");

    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "both rows", |window| rows(window).len() == 4);
    cx.update_window(handle, |_, window, _| {
        let labels = labels(window);
        assert_eq!(labels[0], "Uncommitted changes · 1 unstaged");
        assert!(labels[1].contains("Add a line"), "{labels:?}");
        assert_eq!(labels[2], "Uncommitted changes in side-tree · 1 unstaged");
        assert!(labels[3].contains("Open the workspace"), "{labels:?}");
    })
    .expect("the history");

    // From one checkout's changes straight to the other's.
    click_row(cx, handle, "Uncommitted changes ·");
    settle_until(cx, handle, "this checkout's", |window| {
        shows(window, "in the main tree")
    });
    cx.update_window(handle, |_, window, cx| {
        support::show_sidebar(window, cx);
        window.render_frame(cx);
        assert_eq!(
            window
                .find("proofread-sidebar-uncommitted/side-tree")
                .label(),
            Some("Uncommitted changes in side-tree · 1 unstaged"),
            "the row is named apart from this checkout's"
        );
        window.click("proofread-sidebar-uncommitted/side-tree", cx);
    })
    .expect("choose the worktree's changes in the sidebar");
    settle_until(cx, handle, "the worktree's", |window| {
        shows(window, "in the side tree") && !shows(window, "in the main tree")
    });
}

#[gpui_kit::test]
fn the_arrow_keys_go_through_the_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.change_both();
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the changes", |window| {
        shows(window, "staged line")
    });
    for (key, subject) in [("down", Some("Add a line")), ("up", None)] {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press an arrow");
        settle_until(cx, handle, key, |window| {
            window
                .try_find("proofread-commit-subject")
                .and_then(|found| found.label().map(str::to_owned))
                .as_deref()
                == subject
                && shows(window, "End of the commit") == subject.is_some()
        });
    }
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-uncommitted-header").is_some());
    })
    .expect("back at the changes");
}
