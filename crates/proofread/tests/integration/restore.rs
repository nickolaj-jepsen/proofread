//! UI integration tests: what a restart may bring back.
//!
//! Every test drives the production Proofread window — the repository picker,
//! the worktree picker, the divider, the breadcrumb, the history rows — against
//! temporary repositories created with libgit2 and an application state store in
//! its own temporary directory. Nothing here reads or writes the reviewer's own
//! state: the store is handed to the same composition the desktop bootstrap
//! uses, and a restart is a second real application context reopened against
//! that same store.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, VisualTestContext, point, px,
};
use proofread::{ExtensionSources, StateStore};
use tempfile::TempDir;

use crate::support;

/// A temporary real repository, created with libgit2.
struct Fixture {
    dir: TempDir,
    repository: git2::Repository,
}

impl Fixture {
    fn empty() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        Self { dir, repository }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The directory name the chrome shows for this repository.
    fn display_name(&self) -> String {
        self.path()
            .file_name()
            .expect("a directory name")
            .to_string_lossy()
            .into_owned()
    }

    fn commit(&self, message: &str, files: &[(&str, &str)]) -> git2::Oid {
        for (path, content) in files {
            let full = self.path().join(path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("a fixture directory");
            }
            std::fs::write(full, content).expect("a fixture file");
        }
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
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
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    /// Create an existing linked worktree on its own branch at `at`.
    fn link_worktree(&self, name: &str, at: git2::Oid) -> (TempDir, PathBuf) {
        let checkout = TempDir::new().expect("a temporary checkout directory");
        let linked = checkout.path().join(name);
        let commit = self
            .repository
            .find_commit(at)
            .expect("the worktree's commit");
        self.repository
            .branch(name, &commit, false)
            .expect("a branch for the linked worktree");
        let reference = self
            .repository
            .find_reference(&format!("refs/heads/{name}"))
            .expect("the linked branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        self.repository
            .worktree(name, &linked, Some(&options))
            .expect("create a linked worktree");
        (checkout, linked)
    }

    /// Everything a restart must leave untouched, in both checkouts.
    /// The full name of the branch `HEAD` points at, when it names one.
    ///
    /// Read from the checkout's own `HEAD`, which is the durable fact; the
    /// library's `head()` resolves it to a commit, losing the symbolic name.
    fn head_name(&self, at: &Path) -> Option<String> {
        let repository = git2::Repository::open(at).expect("the checkout");
        let head = std::fs::read_to_string(repository.path().join("HEAD")).ok()?;
        head.trim().strip_prefix("ref: ").map(str::to_owned)
    }

    /// Every reference and the commit it names, sorted, for comparisons.
    fn refs(&self) -> Vec<(String, String)> {
        let mut refs: Vec<(String, String)> = self
            .repository
            .references()
            .expect("refs")
            .map(|reference| {
                let reference = reference.expect("a reference");
                (
                    reference.name().unwrap_or_default().to_owned(),
                    reference
                        .target()
                        .map(|oid| oid.to_string())
                        .unwrap_or_default(),
                )
            })
            .collect();
        refs.sort();
        refs
    }

    fn snapshot(&self) -> Snapshot {
        let mut checkouts = vec![self.path().to_path_buf()];
        let mut snapshots = Vec::new();
        for checkout in checkouts.drain(..) {
            snapshots.push(CheckoutSnapshot::read(&checkout));
        }
        let mut refs: Vec<(String, String)> = self
            .repository
            .references()
            .expect("refs")
            .map(|reference| {
                let reference = reference.expect("a reference");
                (
                    reference.name().unwrap_or_default().to_owned(),
                    reference
                        .target()
                        .map(|oid| oid.to_string())
                        .unwrap_or_default(),
                )
            })
            .collect();
        refs.sort();
        Snapshot {
            refs,
            checkouts: snapshots,
        }
    }

    fn watch_checkout(&self, path: &Path) -> Snapshot {
        let mut refs: Vec<(String, String)> = self
            .repository
            .references()
            .expect("refs")
            .map(|reference| {
                let reference = reference.expect("a reference");
                (
                    reference.name().unwrap_or_default().to_owned(),
                    reference
                        .target()
                        .map(|oid| oid.to_string())
                        .unwrap_or_default(),
                )
            })
            .collect();
        refs.sort();
        Snapshot {
            refs,
            checkouts: vec![CheckoutSnapshot::read(path)],
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    refs: Vec<(String, String)>,
    checkouts: Vec<CheckoutSnapshot>,
}

#[derive(Debug, PartialEq, Eq)]
struct CheckoutSnapshot {
    head: String,
    index: Vec<u8>,
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl CheckoutSnapshot {
    fn read(checkout: &Path) -> Self {
        let repository = git2::Repository::open(checkout).expect("the checkout");
        let head = repository
            .head()
            .ok()
            .and_then(|head| head.target())
            .map(|oid| oid.to_string())
            .unwrap_or_default();
        let index = std::fs::read(repository.path().join("index")).expect("the index");
        let mut files = Vec::new();
        collect(checkout, checkout, &mut files);
        files.sort();
        Self { head, index, files }
    }
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else if let Ok(bytes) = std::fs::read(&path) {
            files.push((
                path.strip_prefix(root)
                    .expect("a relative path")
                    .to_path_buf(),
                bytes,
            ));
        }
    }
}

/// A repository with three commits on `main`.
fn history_fixture() -> (Fixture, [git2::Oid; 3]) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace\n\nAdd the manifest and the first window.",
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/proofread\"]\n",
            ),
            ("notes.txt", "alpha\nbeta\n"),
        ],
    );
    let second = fixture.commit(
        "Split the workspace",
        &[(
            "src/view.rs",
            "//! The production view.\npub const HISTORY_MIN_WIDTH: f32 = 15.0;\n",
        )],
    );
    let head = fixture.commit(
        "Add the diff region",
        &[(
            "src/detail.rs",
            "pub fn render() -> &'static str {\n    \"diff\"\n}\n",
        )],
    );
    (fixture, [root, second, head])
}

/// `target` written relative to this test process's working directory.
///
/// The path is computed from the two absolute paths, so the working directory
/// itself is never changed: a test that moved it would be mutating process
/// state every other test shares.
fn relative_from_cwd(target: &Path) -> PathBuf {
    let cwd = std::env::current_dir().expect("a working directory");
    let target = target
        .canonicalize()
        .expect("the checkout's canonical path");
    let mut cwd_parts: Vec<std::path::Component<'_>> = cwd.components().collect();
    let mut target_parts: Vec<std::path::Component<'_>> = target.components().collect();
    while let (Some(left), Some(right)) = (cwd_parts.first(), target_parts.first())
        && left == right
    {
        cwd_parts.remove(0);
        target_parts.remove(0);
    }
    let mut relative = PathBuf::new();
    for _ in &cwd_parts {
        relative.push("..");
    }
    for part in target_parts {
        relative.push(part.as_os_str());
    }
    relative
}

/// The application-owned state every run of a test keeps to itself.
///
/// It stands in for `${XDG_STATE_HOME}`: a temporary directory outside every
/// repository, with the plugin and data directories beside it so a test never
/// discovers or writes the reviewer's own.
struct Root {
    dir: TempDir,
}

impl Root {
    fn new() -> Self {
        Self {
            dir: TempDir::new().expect("a temporary state directory"),
        }
    }

    fn store(&self) -> StateStore {
        StateStore::at(self.dir.path().join("state/workspace.json"))
    }

    fn state_file(&self) -> PathBuf {
        self.store().path().to_path_buf()
    }

    fn sources(&self) -> ExtensionSources {
        ExtensionSources::at(
            self.dir.path().join("plugins"),
            self.dir.path().join("data"),
        )
    }
}

/// Open the production window with this root's isolated state.
fn open_app(cx: &mut TestAppContext, root: &Root) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(
        cx,
        support::Entry::State(root.sources(), Some(root.store())),
    );
    handle
}

/// Open `path` through the production command, its path field, and its Open button.
fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    support::run_command(window, cx, "switch repository");
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

/// Run queued work until `done` observes the expected state.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("render the Proofread window");
        if reached {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let diagnostics = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let ids = [
                "proofread-context",
                "proofread-titlebar-repository",
                "proofread-repository-head",
                "proofread-repository-unusable",
                "proofread-repository-loading",
            ];
            let markers: Vec<String> = ids
                .iter()
                .map(|id| {
                    window.try_find(*id).map_or_else(
                        || format!("{id}(absent)"),
                        |element| format!("{id}({:?})", element.label().unwrap_or_default()),
                    )
                })
                .collect();
            format!(
                "markers={markers:?} rows={}",
                window.find_all_by_role(Role::ListItem).len()
            )
        })
        .unwrap_or_else(|error| format!("window gone: {error}"));
    panic!("the workspace did not reach the expected state within 30 s: {diagnostics}");
}

fn row_count(window: &gpui_kit::Window) -> usize {
    window.find_all_by_role(Role::ListItem).len()
}

/// The resolved width of a pane, by its production element id.
fn pane_width(window: &gpui_kit::Window, pane_id: &'static str) -> Pixels {
    window.find(pane_id).bounds().size.width
}

#[gpui_kit::test]
fn a_restart_restores_the_last_repository_worktree_and_actual_branch(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let root = Root::new();
    let before = fixture.watch_checkout(&linked);
    let before_main = fixture.snapshot();

    // The first run visits an existing worktree of a real repository.
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the linked worktree");
    settle_until(cx, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // The visit was committed to the application's own state directory, which
    // is outside both checkouts.
    let state = root.state_file();
    let text = std::fs::read_to_string(&state).expect("the workspace state was written");
    assert!(
        text.contains(&linked.to_string_lossy().to_string()),
        "the state names the checkout the reviewer was in: {text}"
    );
    assert!(
        state.starts_with(root.dir.path()),
        "the state lives in this run's own application state directory: {state:?}"
    );
    assert!(
        !state.starts_with(fixture.path()),
        "the state is not inside the main checkout: {state:?}"
    );
    assert!(
        !state.starts_with(&linked),
        "the state is not inside the linked checkout: {state:?}"
    );
    assert_eq!(
        text.matches("\"name\"").count(),
        1,
        "the main checkout and its linked worktree are one recent repository: {text}"
    );

    // A restart is a second real application context against the same store.
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-titlebar-repository").label(),
                Some(fixture.display_name().as_str()),
                "the repository the reviewer was in is restored"
            );
            assert_eq!(
                window.find("proofread-repository-head").label(),
                Some("branch review"),
                "the restored branch is the one actually checked out, read again"
            );
        })
        .expect("render the restored window");

    // The recent repository is offered by the picker without reopening a dialog
    // path by hand.
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-repository-switch", cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(format!("proofread-repository/{}", linked.display()))
                    .is_some(),
                "the recent repository is offered for return"
            );
        })
        .expect("open the repository picker after a restart");

    // Neither run moved anything: refs, HEAD, index, and working files are
    // byte-identical in both checkouts.
    assert_eq!(fixture.watch_checkout(&linked), before);
    assert_eq!(fixture.snapshot(), before_main);
}

/// A workspace file written by a build from before the store moved crates is
/// read from, and later saved to, the literal `$XDG_STATE_HOME/proofread/
/// workspace.json` location: the bytes are seeded by hand at a path spelled out
/// here, not produced or located by the current writer or resolver.
#[gpui_kit::test]
fn a_workspace_file_saved_before_the_store_moved_is_restored_and_updated_in_place(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let xdg_state_home = TempDir::new().expect("an isolated XDG_STATE_HOME");
    let file = xdg_state_home.path().join("proofread/workspace.json");
    std::fs::create_dir_all(file.parent().expect("a directory")).expect("the state directory");
    let repository = format!("{}/.git", fixture.path().display());
    let seeded = format!(
        "{{\n  \"version\": 2,\n  \"recent_repositories\": [\n    {{\n      \"repository\": {repository:?},\n      \"name\": {name:?},\n      \"worktree\": {worktree:?}\n    }}\n  ],\n  \"active\": {{\n    \"repository\": {repository:?},\n    \"worktree\": {worktree:?}\n  }},\n  \"layout\": {{\n    \"history_width_rem\": 31.5\n  }}\n}}",
        name = fixture.display_name(),
        worktree = fixture.path().display().to_string(),
    );
    std::fs::write(&file, &seeded).expect("seed the old bytes");

    cx.update(proofread::init);
    let sources = ExtensionSources::at(
        xdg_state_home.path().join("plugins"),
        xdg_state_home.path().join("data"),
    );
    let store = StateStore::at(&file);
    let (handle, _view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-titlebar-repository").label(),
            Some(fixture.display_name().as_str()),
            "the repository saved in the old file is restored"
        );
    })
    .expect("render the restored window");

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the linked worktree");
    settle_until(cx, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    cx.run_until_parked();

    let text = std::fs::read_to_string(&file).expect("the same file is still there");
    assert_ne!(text, seeded, "the later save replaced the seeded bytes");
    assert!(
        text.contains(&linked.to_string_lossy().to_string()),
        "the later save went to the same file: {text}"
    );
    assert!(
        text.contains("31.5"),
        "the seeded layout is carried through the save: {text}"
    );
    let siblings = std::fs::read_dir(file.parent().expect("a directory"))
        .expect("readable")
        .count();
    assert_eq!(siblings, 1, "no second state file appeared beside it");
}

#[gpui_kit::test]
fn a_restart_restores_the_history_width_the_reviewer_dragged(cx: &mut TestAppContext) {
    let root = Root::new();
    let handle = open_app(cx, &root);
    let dragged = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let divider = window.find(("resizable-handle", 1_usize));
            assert!(divider.visible(), "the split has a draggable divider");
            let start = divider.bounds().center();
            window.drag(start, point(start.x + px(120.), start.y), cx);
            window.render_frame(cx);
            pane_width(window, "proofread-list-column")
        })
        .expect("drag the divider in the first run");
    cx.run_until_parked();
    assert!(
        root.state_file().exists(),
        "the divider drag was written to the application's own state"
    );

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        (pane_width(window, "proofread-list-column").as_f32() - dragged.as_f32()).abs() <= 1.
    });
}

#[gpui_kit::test]
fn a_restart_restores_the_sidebar_width_and_whether_it_was_hidden(cx: &mut TestAppContext) {
    let root = Root::new();
    let handle = open_app(cx, &root);
    let dragged = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let divider = window.find(("resizable-handle", 0_usize));
            assert!(divider.visible(), "the sidebar has a draggable divider");
            let start = divider.bounds().center();
            window.drag(start, point(start.x + px(40.), start.y), cx);
            window.render_frame(cx);
            pane_width(window, "proofread-sidebar")
        })
        .expect("drag the sidebar's divider in the first run");
    cx.run_until_parked();

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        (pane_width(window, "proofread-sidebar").as_f32() - dragged.as_f32()).abs() <= 1.
    });

    // Hiding it is remembered too, and showing it again brings the width back.
    restarted
        .update_window(handle, |_, window, cx| {
            window.press("ctrl-b", cx);
            window.render_frame(cx);
        })
        .expect("hide the sidebar");
    restarted.run_until_parked();
    let mut third = restarted.new_app();
    let handle = open_app(&mut third, &root);
    third
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .try_find("proofread-sidebar")
                    .is_none_or(|sidebar| sidebar.bounds().size.width < px(1.)),
                "the sidebar stays hidden after a restart"
            );
            assert_eq!(
                window.find("proofread-sidebar-toggle").label(),
                Some("Show the repository sidebar")
            );
            window.press("ctrl-b", cx);
            window.render_frame(cx);
        })
        .expect("show the sidebar again");
    settle_until(&mut third, handle, |window| {
        (pane_width(window, "proofread-sidebar").as_f32() - dragged.as_f32()).abs() <= 1.
    });
}

#[gpui_kit::test]
fn a_workspace_file_from_before_the_sidebar_still_loads(cx: &mut TestAppContext) {
    let root = Root::new();
    std::fs::create_dir_all(root.state_file().parent().expect("a state directory"))
        .expect("the state directory");
    std::fs::write(
        root.state_file(),
        "{\"version\":2,\"layout\":{\"history_width_rem\":30}}",
    )
    .expect("a file written before the sidebar");
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let rem = window.rem_size().as_f32();
        assert!(
            (pane_width(window, "proofread-list-column").as_f32() - 30. * rem).abs() <= 1.,
            "the list column's saved width is kept"
        );
        assert!(
            pane_width(window, "proofread-sidebar").as_f32() > 1.,
            "the sidebar is shown by default"
        );
    })
    .expect("open with an older workspace file");
}

/// A tiling compositor may configure a larger window after the application's
/// requested-size first frame. Exercise the same public resize lifecycle on
/// each launch, rather than assuming the requested size is the final viewport.
#[gpui_kit::test]
fn a_tiling_configure_does_not_rescale_the_restored_user_width(cx: &mut TestAppContext) {
    assert_tiling_restore(cx, 120.);
}

#[gpui_kit::test]
fn a_wide_preference_survives_a_smaller_first_frame_before_tiling(cx: &mut TestAppContext) {
    assert_tiling_restore(cx, 450.);
}

fn assert_tiling_restore(cx: &mut TestAppContext, distance: f32) {
    fn tile(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("the requested-size first frame");
        cx.simulate_window_resize(handle, gpui_kit::size(px(1400.), px(1000.)));
        for _ in 0..2 {
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("the compositor's configured frame");
        }
    }
    let root = Root::new();
    let handle = open_app(cx, &root);
    tile(cx, handle);
    let dragged = cx
        .update_window(handle, |_, window, cx| {
            let divider = window.find(("resizable-handle", 1_usize));
            let start = divider.bounds().center();
            window.drag(start, point(start.x + px(distance), start.y), cx);
            window.render_frame(cx);
            pane_width(window, "proofread-list-column")
        })
        .expect("choose a pane width in the tiled window");
    cx.run_until_parked();
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    tile(&mut restarted, handle);
    let restored = restarted
        .update_window(handle, |_, window, _| {
            pane_width(window, "proofread-list-column")
        })
        .expect("measure the restored tiled window");
    assert!(
        (restored.as_f32() - dragged.as_f32()).abs() <= 1.,
        "the same final viewport must restore the user's width, not scale its first-frame basis: dragged={dragged:?}, restored={restored:?}"
    );
}

#[gpui_kit::test]
fn a_small_window_clamps_the_restored_width_without_losing_it(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, _linked) = fixture.link_worktree("review", second);
    let root = Root::new();
    let before = fixture.snapshot();

    // The first run visits the repository and gives the history pane a width
    // that only a comfortable window has room for.
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    let dragged = cx
        .update_window(handle, |_, window, cx| {
            let divider = window.find(("resizable-handle", 1_usize));
            let start = divider.bounds().center();
            window.drag(start, point(start.x + px(260.), start.y), cx);
            window.render_frame(cx);
            pane_width(window, "proofread-list-column")
        })
        .expect("drag the divider wide in the first run");
    cx.run_until_parked();

    // The same saved width in the smallest window the workspace supports: both
    // panes stay reachable instead of one being pushed out of the window.
    let mut small = cx.new_app();
    let handle = open_app(&mut small, &root);
    let minimum = small.update(|cx| proofread::min_window_size(cx));
    small.simulate_window_resize(handle, minimum);
    settle_until(&mut small, handle, |window| row_count(window) == 3);
    small
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let viewport = window.viewport_size();
            let rem = window.rem_size();
            let history = window.find("proofread-list-column").bounds();
            let detail = window.find("proofread-main-area").bounds();
            assert!(
                detail.size.width >= proofread::DETAIL_MIN_WIDTH.to_pixels(rem),
                "the detail pane keeps its usable minimum: {:?}",
                detail.size.width
            );
            assert!(
                history.size.width >= proofread::HISTORY_MIN_WIDTH.to_pixels(rem),
                "the history pane keeps its usable minimum: {:?}",
                history.size.width
            );
            assert!(
                detail.right() <= viewport.width + px(1.),
                "the detail pane is still inside the window: {:?} vs {viewport:?}",
                detail.right()
            );
            assert!(
                history.size.width.as_f32() < dragged.as_f32() - 40.,
                "the restored width was fitted to this window, not restored whole: \
                 {:?} vs {dragged:?}",
                history.size.width
            );
            // The small window still navigates normally: choosing the other
            // checkout commits a new context, and with it the layout. The
            // narrow window collapses the sidebar; the reviewer brings it back.
            support::show_sidebar(window, cx);
            window.press("ctrl-shift-w", cx);
            window.render_frame(cx);
        })
        .expect("render the minimum-size window");
    settle_until(&mut small, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    small
        .update_window(handle, |_, window, cx| {
            window.click("proofread-worktree/review", cx);
        })
        .expect("choose the linked worktree in the small window");
    settle_until(&mut small, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    small.run_until_parked();
    // The fit was this window's limit, not the reviewer's choice: the next run
    // in a comfortable window brings the dragged width back, even though the
    // small window committed a context while the width was fitted.
    let mut comfortable = cx.new_app();
    let handle = open_app(&mut comfortable, &root);
    settle_until(&mut comfortable, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(&mut comfortable, handle, |window| {
        (pane_width(window, "proofread-list-column").as_f32() - dragged.as_f32()).abs() <= 1.
    });
    assert_eq!(
        fixture.snapshot(),
        before,
        "restoring, fitting, and navigating read every checkout without moving one"
    );
}

#[gpui_kit::test]
fn the_restored_width_follows_the_interface_scale(cx: &mut TestAppContext) {
    let root = Root::new();
    let handle = open_app(cx, &root);
    let (dragged, rem) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let divider = window.find(("resizable-handle", 1_usize));
            let start = divider.bounds().center();
            window.drag(start, point(start.x + px(120.), start.y), cx);
            window.render_frame(cx);
            (
                pane_width(window, "proofread-list-column"),
                window.rem_size(),
            )
        })
        .expect("drag the divider in the first run");
    cx.run_until_parked();
    let width_rem = dragged.as_f32() / rem.as_f32();

    // A restart at a larger interface scale reads the same proportion in the
    // new scale rather than a frozen pixel width.
    let mut zoomed = cx.new_app();
    zoomed.update(proofread::init);
    zoomed.update(|cx| gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(20.)));
    let (handle, _view) = support::open_app(
        &mut zoomed,
        support::Entry::State(root.sources(), Some(root.store())),
    );
    settle_until(&mut zoomed, handle, |window| {
        (pane_width(window, "proofread-list-column").as_f32() - width_rem * 20.).abs() <= 1.
    });
}

/// Every byte of a saved document that this build cannot trust.
fn unusable_documents() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("malformed", b"{ this is not a document".to_vec()),
        (
            "incompatible version",
            br#"{"version":4,"recent_repositories":[],"active":null,"layout":{"history_width_rem":30}}"#
                .to_vec(),
        ),
        (
            "not even utf-8",
            vec![0xff, 0xfe, 0x00, 0x7b, 0x22, 0x80],
        ),
        ("oversized", {
            let mut document = br#"{"version":1,"recent_repositories":["#.to_vec();
            document.extend(std::iter::repeat_n(b'a', 300 * 1024));
            document.extend_from_slice(b"]}");
            document
        }),
    ]
}

#[gpui_kit::test]
fn unusable_saved_state_still_starts_and_can_be_replaced(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    for (kind, document) in unusable_documents() {
        let root = Root::new();
        std::fs::create_dir_all(root.state_file().parent().expect("a directory"))
            .expect("create the state directory");
        std::fs::write(root.state_file(), &document).expect("write an unusable document");

        let handle = open_app(cx, &root);
        settle_until(cx, handle, |window| {
            window.find("proofread-context").label() == Some("No repository")
        });
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window.find("proofread-history-empty").visible(),
                "{kind} state starts with an empty workspace instead of failing"
            );
            assert_eq!(
                pane_width(window, "proofread-list-column"),
                proofread::HISTORY_INITIAL_WIDTH.to_pixels(window.rem_size()),
                "{kind} state is adopted by nothing, not even its layout"
            );
            assert!(
                support::command_label(window, cx, "open repository", "open-repository").is_some(),
                "{kind} state leaves the repository command available"
            );
        })
        .expect("render the recovered window");

        // The ordinary controls replace the unusable state.
        cx.update_window(handle, |_, window, cx| {
            open_repository(window, cx, fixture.path());
        })
        .expect("open a repository after unusable state");
        settle_until(cx, handle, |window| row_count(window) == 3);
        cx.run_until_parked();
        let replaced = std::fs::read_to_string(root.state_file()).expect("the state was replaced");
        assert!(
            replaced.starts_with("{\n  \"version\": 2"),
            "{kind} state was replaced by a readable document: {replaced}"
        );
        assert!(
            replaced.contains(&fixture.path().to_string_lossy().to_string()),
            "{kind} state now records the repository the reviewer opened"
        );
    }
}

#[gpui_kit::test]
fn an_unreadable_state_file_still_starts_and_still_saves(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;

    let (fixture, _) = history_fixture();
    let root = Root::new();
    std::fs::create_dir_all(root.state_file().parent().expect("a directory"))
        .expect("create the state directory");
    std::fs::write(root.state_file(), b"{\"version\":1}").expect("write a state file");
    std::fs::set_permissions(root.state_file(), std::fs::Permissions::from_mode(0o000))
        .expect("make the state file unreadable");

    let handle = open_app(cx, &root);
    settle_until(cx, handle, |window| {
        window.find("proofread-context").label() == Some("No repository")
    });
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open a repository with an unreadable state file");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // The write path replaces the unreadable file rather than failing with it.
    std::fs::set_permissions(root.state_file(), std::fs::Permissions::from_mode(0o600))
        .expect("restore the state file's permissions");
    let text = std::fs::read_to_string(root.state_file()).expect("a readable state file");
    assert!(
        text.contains(&fixture.path().to_string_lossy().to_string()),
        "the unreadable file was replaced: {text}"
    );
}

#[gpui_kit::test]
fn a_missing_saved_checkout_does_not_prevent_opening_another_repository(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    let (other, _) = history_fixture();
    let root = Root::new();
    let missing = fixture.path().to_path_buf();

    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the first repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // The saved checkout is gone — moved, deleted, or on a volume that is not
    // mounted — before the next start.
    drop(fixture);
    assert!(!missing.exists(), "the saved checkout no longer exists");

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-repository-unusable").is_some()
    });
    restarted
        .update_window(handle, |_, window, cx| {
            let message = window.find("proofread-repository-unusable");
            assert!(message.visible());
            assert!(
                message
                    .label()
                    .unwrap_or_default()
                    .contains("could not be opened"),
                "the missing checkout is stated: {:?}",
                message.label()
            );
            // A stale saved location is replaced through the ordinary command,
            // not a special recovery path.
            open_repository(window, cx, other.path());
        })
        .expect("open another repository after a failed restore");
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-titlebar-repository").label(),
                Some(other.display_name().as_str()),
                "the repository the reviewer opened replaced the stale one"
            );
            assert_eq!(
                window.find("proofread-repository-head").label(),
                Some("branch main")
            );
        })
        .expect("render the replacement repository");
    restarted.run_until_parked();
    let text = std::fs::read_to_string(root.state_file()).expect("the state was rewritten");
    assert!(
        text.contains(&other.path().to_string_lossy().to_string()),
        "the replacement is what the next restart restores: {text}"
    );
}

#[gpui_kit::test]
fn a_late_restore_never_replaces_a_repository_the_reviewer_opened(cx: &mut TestAppContext) {
    let (saved, _) = history_fixture();
    let (chosen, _) = history_fixture();
    let root = Root::new();

    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, saved.path());
    })
    .expect("open the repository that will be saved");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // The next start begins reading the saved repository, and the reviewer
    // chooses another one before that read can be applied.
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    restarted
        .update_window(handle, |_, window, cx| {
            open_repository(window, cx, chosen.path());
        })
        .expect("open another repository immediately");
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-titlebar-repository").label() == Some(chosen.display_name().as_str())
    });
    // Give any remaining startup work the time and frames it would need to
    // arrive, then check again: an answer about the saved repository must not
    // re-enter the workspace after the reviewer chose another one.
    for _ in 0..30 {
        restarted.run_until_parked();
        restarted
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find("proofread-titlebar-repository").label(),
                    Some(chosen.display_name().as_str()),
                    "the reviewer's own choice is still the open repository"
                );
            })
            .expect("render after the startup reads settle");
        std::thread::sleep(Duration::from_millis(25));
    }
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted.run_until_parked();
    let text = std::fs::read_to_string(root.state_file()).expect("the state was rewritten");
    assert!(
        text.contains(&chosen.path().to_string_lossy().to_string()),
        "the reviewer's later choice is what a future restart restores: {text}"
    );
}

/// The plugin the workspace tests approve: a separately loaded fixture.
const FIXTURE_PLUGIN: &str = "dev.proofread.fixture.comparison";

fn plugin_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn copy_directory(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a fixture directory");
    for entry in std::fs::read_dir(from).expect("read the fixture directory") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture entry type").is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a fixture file");
        }
    }
}

#[gpui_kit::test]
fn a_restart_never_approves_a_plugin_again(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    let root = Root::new();
    copy_directory(
        &plugin_fixture("comparison-plugin"),
        &root.dir.path().join("plugins/comparison-plugin"),
    );

    // The first run approves the plugin it found, and visits a repository.
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "Plugins");
        window.render_frame(cx);
        window.click(format!("plugin-approve-{FIXTURE_PLUGIN}"), cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(format!("plugin-unload-{FIXTURE_PLUGIN}"))
                .is_some(),
            "the fixture is loaded in the run that approved it"
        );
        window.click("plugins-close", cx);
        window.render_frame(cx);
    })
    .expect("approve the fixture plugin");
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open a repository in the approving run");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // Discovery is inert in the next run: the plugin is offered for approval
    // again, and nothing of the previous session's execution is revived.
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window
            .try_find(format!("proofread-repository/{}", fixture.path().display()))
            .is_some()
            || window.find("proofread-titlebar-repository").label()
                == Some(fixture.display_name().as_str())
    });
    restarted
        .update_window(handle, |_, window, cx| {
            support::run_command(window, cx, "Plugins");
            window.render_frame(cx);
            assert!(
                window
                    .try_find(format!("plugin-approve-{FIXTURE_PLUGIN}"))
                    .is_some(),
                "the plugin is discovered but not approved after a restart"
            );
            assert!(
                window
                    .try_find(format!("plugin-unload-{FIXTURE_PLUGIN}"))
                    .is_none(),
                "no plugin session survives a restart"
            );
        })
        .expect("open the plugin sheet after a restart");

    let text = std::fs::read_to_string(root.state_file()).expect("the state was written");
    assert!(
        !text.contains(FIXTURE_PLUGIN) && !text.to_lowercase().contains("plugin"),
        "nothing about plugins is persisted: {text}"
    );
}

#[gpui_kit::test]
fn a_restart_states_the_branch_that_is_actually_checked_out(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let root = Root::new();

    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the first run sees the branch it opened"
        );
    })
    .expect("render the first run");
    cx.run_until_parked();

    // Between runs the checkout moved outside Proofread: another branch is
    // checked out by the reviewer's own Git, not by this application.
    let commit = fixture
        .repository
        .find_commit(second)
        .expect("the second commit");
    fixture
        .repository
        .branch("review", &commit, false)
        .expect("an existing branch");
    fixture
        .repository
        .set_head("refs/heads/review")
        .expect("the checkout moved outside the application");
    support::match_files_to_head(&fixture.repository);

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        support::worktree_is_current(window, &fixture.display_name())
    });
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-repository-head").label(),
                Some("branch review"),
                "the restored context states the branch the checkout actually holds now"
            );
        })
        .expect("render the restarted window");
    let head = std::fs::read_to_string(fixture.repository.path().join("HEAD"))
        .expect("the checkout's HEAD");
    assert_eq!(
        head.trim(),
        "ref: refs/heads/review",
        "the restart read the checkout instead of moving it back"
    );
}

#[gpui_kit::test]
fn a_repository_opened_by_a_relative_path_restores_after_a_restart(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    let before = fixture.snapshot();
    let root = Root::new();
    let relative = relative_from_cwd(fixture.path());
    assert!(
        !relative.is_absolute(),
        "the test opens a path relative to its working directory: {relative:?}"
    );

    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &relative);
    })
    .expect("open a repository by a relative path");
    settle_until(cx, handle, |window| row_count(window) == 3);
    settle_until(cx, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixture.display_name().as_str())
    });
    cx.run_until_parked();

    // What is written is the actual checkout, not the relative text that was
    // typed: a path relative to this process's working directory would mean
    // nothing to the next run.
    let text = std::fs::read_to_string(root.state_file()).expect("the workspace state was written");
    let checkout = fixture
        .path()
        .canonicalize()
        .expect("the checkout's canonical path");
    assert!(
        text.contains(&checkout.to_string_lossy().to_string()),
        "the actual checkout the relative path named is stored: {text}"
    );
    assert!(
        !text.contains(&format!("\"worktree\": \"{}\"", relative.display())),
        "the relative text is not itself stored as a location: {text}"
    );
    let stored: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("\"worktree\""))
        .collect();
    assert!(!stored.is_empty(), "a checkout was recorded: {text}");
    for line in stored {
        assert!(
            line.contains(": \"/"),
            "every recorded checkout is an absolute path: {line}"
        );
    }

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixture.display_name().as_str())
    });
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-repository-head").label(),
                Some("branch main"),
                "the restored checkout states the branch it actually holds"
            );
        })
        .expect("render the restarted window");
    assert_eq!(
        fixture.snapshot(),
        before,
        "opening by a relative path and restoring it moved nothing"
    );
}

/// Wait, in bounded steps, until the window this test opened is gone.
///
/// A deferred close removes the window from the application's own update, so
/// the test only observes it here; nothing in the test removes it.
fn wait_until_closed(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        cx.run_until_parked();
        if cx.windows().is_empty() {
            return;
        }
        if cx
            .update_window(handle, |_, window, cx| window.render_frame(cx))
            .is_err()
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the window did not close within 30 s");
}

#[gpui_kit::test]
fn a_normal_close_waits_for_the_queued_layout_then_the_window_goes(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // One uninterrupted sequence: the divider moves — which queues the save —
    // and the platform is asked to close, before the writer has run.
    let mut visual = VisualTestContext::from_window(handle, cx);
    let dragged = visual.update(|window, cx| {
        let divider = window.find(("resizable-handle", 1_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);
        pane_width(window, "proofread-list-column")
    });
    let closed = visual.simulate_close();
    assert!(
        !closed,
        "the close waits while the layout it just changed is on its way to disk"
    );
    assert_eq!(
        visual.windows().len(),
        1,
        "the window is still there while the queued state is written"
    );

    // The writer finishes and the close the reviewer asked for completes by
    // itself: no second click, and no wait for anything else.
    wait_until_closed(&mut visual, handle);

    // The layout and the repository that were being written are what the next
    // run restores.
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixture.display_name().as_str())
    });
    settle_until(&mut restarted, handle, |window| {
        (pane_width(window, "proofread-list-column").as_f32() - dragged.as_f32()).abs() <= 1.
    });
}

#[gpui_kit::test]
fn a_normal_close_after_a_worktree_change_keeps_that_worktree(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, _linked) = fixture.link_worktree("review", second);
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the linked worktree");
    settle_until(cx, handle, |window| {
        support::worktree_is_current(window, "review")
    });

    // The reviewer closes immediately after the navigation landed. Whether the
    // queued save had already drained is not the test's to decide; either way
    // the navigation was committed, so the next run must have it.
    let mut visual = VisualTestContext::from_window(handle, cx);
    if visual.simulate_close() {
        // A close the workspace does not defer is the platform's to perform.
        cx.update_window(handle, |_, window, _| window.remove_window())
            .expect("close the window the workspace allowed");
    }
    wait_until_closed(&mut visual, handle);

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
}

#[gpui_kit::test]
fn a_normal_close_is_not_held_forever_when_the_state_cannot_be_written(cx: &mut TestAppContext) {
    let root = Root::new();
    // A state file whose directory cannot be created: its parent is a file.
    let blocker = root.dir.path().join("not-a-directory");
    std::fs::write(&blocker, b"a file, not a directory").expect("a blocking file");
    let store = StateStore::at(blocker.join("workspace.json"));
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::State(root.sources(), Some(store)));

    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.update(|window, cx| {
        window.render_frame(cx);
        let divider = window.find(("resizable-handle", 1_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);
    });
    let closed = visual.simulate_close();
    assert!(!closed, "the close waits for the write that was queued");
    wait_until_closed(&mut visual, handle);
    assert!(
        !blocker.join("workspace.json").exists(),
        "the failed write left nothing behind, and the close was not held for ever"
    );
}

/// A repository with one commit on `main`.
fn one_commit_fixture() -> Fixture {
    let fixture = Fixture::empty();
    fixture.commit("Only commit", &[("README.md", "hello\n")]);
    fixture
}

/// Assert that the repository picker draws these rows in this order.
fn picker_repository_order(window: &mut gpui_kit::Window, paths: &[&Path]) {
    let mut drawn: Vec<(f32, String)> = Vec::new();
    for path in paths {
        let id = format!("proofread-repository/{}", path.display());
        if let Some(row) = window.try_find(id) {
            drawn.push((
                row.bounds().top().as_f32(),
                path.file_name()
                    .expect("a directory name")
                    .to_string_lossy()
                    .into_owned(),
            ));
        }
    }
    drawn.sort_by(|left, right| left.0.total_cmp(&right.0));
    let names: Vec<&str> = drawn.iter().map(|(_, name)| name.as_str()).collect();
    let expected: Vec<String> = paths
        .iter()
        .filter_map(|path| {
            drawn
                .iter()
                .find(|(_, name)| {
                    Some(name.as_str())
                        == path
                            .file_name()
                            .map(|n| n.to_str().unwrap_or_default())
                            .map(str::to_owned)
                            .as_deref()
                })
                .map(|(_, name)| name.clone())
        })
        .collect();
    assert_eq!(
        names,
        expected.iter().map(String::as_str).collect::<Vec<&str>>(),
        "the restored recents are drawn most recent first: {drawn:?}"
    );
    for window_pair in drawn.windows(2) {
        assert!(
            window_pair[0].0 < window_pair[1].0,
            "picker rows are distinct and ordered: {drawn:?}"
        );
    }
}

#[gpui_kit::test]
fn recent_repositories_restore_in_order_without_growing_past_the_navigator(
    cx: &mut TestAppContext,
) {
    let fixtures: Vec<Fixture> = (0..9).map(|_| one_commit_fixture()).collect();
    let root = Root::new();
    let handle = open_app(cx, &root);
    for fixture in &fixtures {
        cx.update_window(handle, |_, window, cx| {
            open_repository(window, cx, fixture.path());
        })
        .expect("open a repository through the command");
        settle_until(cx, handle, |window| {
            window.find("proofread-titlebar-repository").label()
                == Some(fixture.display_name().as_str())
        });
        settle_until(cx, handle, |window| row_count(window) == 1);
    }
    cx.run_until_parked();

    // Eight most recent, newest first: the oldest visit fell out of the list the
    // navigator keeps, so the restart restores exactly that window of history.
    let newest_first: Vec<&Fixture> = fixtures.iter().rev().take(8).collect();
    let paths: Vec<&Path> = newest_first.iter().map(|fixture| fixture.path()).collect();

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixtures[8].display_name().as_str())
    });
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-repository-switch", cx);
            window.render_frame(cx);
            for fixture in &newest_first {
                assert!(
                    window
                        .try_find(format!("proofread-repository/{}", fixture.path().display()))
                        .is_some(),
                    "{} is offered after the restart",
                    fixture.display_name()
                );
            }
            assert!(
                window
                    .try_find(format!(
                        "proofread-repository/{}",
                        fixtures[0].path().display()
                    ))
                    .is_none(),
                "the ninth repository is past what the navigator keeps"
            );
            picker_repository_order(window, &paths);
            // Choosing a restored recent opens it through the ordinary path.
            window.click(
                format!("proofread-repository/{}", fixtures[4].path().display()),
                cx,
            );
        })
        .expect("choose a restored recent repository");
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixtures[4].display_name().as_str())
    });
    settle_until(&mut restarted, handle, |window| row_count(window) == 1);
    restarted.run_until_parked();

    // Revisiting a repository that is already recent moves it up instead of
    // listing it twice, and the list stays bounded.
    let mut third = cx.new_app();
    let handle = open_app(&mut third, &root);
    settle_until(&mut third, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixtures[4].display_name().as_str())
    });
    let expected: Vec<&Fixture> = std::iter::once(&fixtures[4])
        .chain(
            fixtures[3..]
                .iter()
                .rev()
                .filter(|fixture| fixture.path() != fixtures[4].path()),
        )
        .collect();
    third
        .update_window(handle, |_, window, cx| {
            window.click("proofread-repository-switch", cx);
            window.render_frame(cx);
            for fixture in &expected {
                assert!(
                    window
                        .try_find(format!("proofread-repository/{}", fixture.path().display()))
                        .is_some(),
                    "{} is offered again",
                    fixture.display_name()
                );
            }
            let paths: Vec<&Path> = expected.iter().map(|fixture| fixture.path()).collect();
            picker_repository_order(window, &paths);
        })
        .expect("open the restored recents");
}

/// Two real repositories where the filesystem's `..` and a lexical one differ.
///
/// `root/alias` is a symbolic link to `root/physical/child`, so the path
/// `root/alias/../project` names `root/physical/project` on a real filesystem —
/// the link is followed and `..` then steps out of the link's target — while
/// reading the same text without following links names `root/project`. Both are
/// real repositories with their own branch and history, so landing on the wrong
/// one is visible in the commit count, the branch, and the checkout's files.
struct LinkedProjects {
    root: TempDir,
    physical: PathBuf,
    lexical: PathBuf,
    input: PathBuf,
}

impl LinkedProjects {
    fn new() -> Self {
        let root = TempDir::new().expect("a temporary root");
        let physical = root.path().join("physical");
        std::fs::create_dir_all(physical.join("child")).expect("the link's target");
        std::os::unix::fs::symlink(physical.join("child"), root.path().join("alias"))
            .expect("a symbolic link to the physical checkout's sibling");
        repository_at(
            &physical.join("project"),
            "alpha",
            &[
                ("Open the physical project", "a-one.txt"),
                ("Split the physical project", "a-two.txt"),
                ("Ship the physical project", "a-three.txt"),
            ],
        );
        repository_at(
            &root.path().join("project"),
            "beta",
            &[("Only the lexical project", "b-only.txt")],
        );
        Self {
            physical: physical.join("project"),
            lexical: root.path().join("project"),
            input: root.path().join("alias/../project"),
            root,
        }
    }

    /// Both checkouts as they are, for the no-mutation comparison.
    fn snapshot(&self) -> (CheckoutSnapshot, CheckoutSnapshot) {
        (
            CheckoutSnapshot::read(&self.physical),
            CheckoutSnapshot::read(&self.lexical),
        )
    }
}

/// One repository at an explicit directory and branch, one file per commit.
fn repository_at(path: &Path, branch: &str, commits: &[(&str, &str)]) -> git2::Repository {
    std::fs::create_dir_all(path).expect("a repository directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(branch);
    let repository = git2::Repository::init_opts(path, &options).expect("a new repository");
    for (message, file) in commits {
        std::fs::write(path.join(file), format!("{message}\n")).expect("a fixture file");
        let mut index = repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let parent = repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit");
    }
    repository
}

/// The repository the symlinked path really names, and nothing of the other one.
fn assert_the_physical_project(window: &mut gpui_kit::Window) {
    assert_eq!(
        row_count(window),
        3,
        "the physical project's three commits are shown, not the other project's one"
    );
    assert_eq!(
        window.find("proofread-repository-head").label(),
        Some("branch alpha"),
        "the checkout that was opened holds branch alpha"
    );
}

#[gpui_kit::test]
fn a_symlinked_dot_dot_path_restores_the_repository_it_actually_opened(cx: &mut TestAppContext) {
    let projects = LinkedProjects::new();
    let before = projects.snapshot();
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &projects.input);
    })
    .expect("open the repository through the symlinked path");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| assert_the_physical_project(window))
        .expect("render the opened repository");
    cx.run_until_parked();

    // What is persisted is the location the reviewer opened, which the file
    // system resolves to the physical checkout. It is not a lexical rewrite of
    // that text, which would name the other repository.
    let text = std::fs::read_to_string(root.state_file()).expect("the workspace state was written");
    assert!(
        text.contains(&projects.input.to_string_lossy().to_string()),
        "the opened location is what is stored: {text}"
    );
    assert!(
        !text.contains(&format!("\"worktree\": \"{}\"", projects.lexical.display())),
        "the lexical reading of that path is not what is stored: {text}"
    );

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch alpha")
    });
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted
        .update_window(handle, |_, window, cx| {
            assert_the_physical_project(window);
            // The restored recent is the checkout that was opened; the
            // repository the lexical path would have named is not offered.
            window.click("proofread-repository-switch", cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(format!("proofread-repository/{}", projects.input.display()))
                    .is_some(),
                "the opened checkout is offered for return"
            );
            assert!(
                window
                    .try_find(format!(
                        "proofread-repository/{}",
                        projects.lexical.display()
                    ))
                    .is_none(),
                "the other project is not offered"
            );
        })
        .expect("open the picker after the restart");
    assert_eq!(
        projects.snapshot(),
        before,
        "neither checkout was moved by opening, restoring, or listing"
    );
}

#[gpui_kit::test]
fn a_relative_dot_dot_path_through_a_symlink_restores_the_opened_repository(
    cx: &mut TestAppContext,
) {
    let projects = LinkedProjects::new();
    let before = projects.snapshot();
    let relative = relative_from_cwd(projects.root.path()).join("alias/../project");
    assert!(
        !relative.is_absolute(),
        "the test opens a path relative to its working directory: {relative:?}"
    );

    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &relative);
    })
    .expect("open the repository through the relative symlinked path");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| assert_the_physical_project(window))
        .expect("render the opened repository");
    cx.run_until_parked();

    // The stored location is absolute and keeps the `..` that the file system
    // reads through the link; only turning it into an absolute path was needed.
    let text = std::fs::read_to_string(root.state_file()).expect("the workspace state was written");
    assert!(
        text.contains("alias/../project"),
        "the filesystem-significant `..` is kept: {text}"
    );
    for line in text.lines().filter(|line| line.contains("\"worktree\"")) {
        assert!(
            line.contains(": \"/"),
            "every recorded checkout is absolute: {line}"
        );
    }

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch alpha")
    });
    settle_until(&mut restarted, handle, |window| row_count(window) == 3);
    restarted
        .update_window(handle, |_, window, _| assert_the_physical_project(window))
        .expect("render the restarted window");
    assert_eq!(
        projects.snapshot(),
        before,
        "neither checkout was moved by opening or restoring"
    );
}

/// An existing local branch at an earlier commit, so it can be checked out in
/// place (it is checked out nowhere else yet).
fn branch_at(fixture: &Fixture, name: &str, at: git2::Oid) {
    let commit = fixture
        .repository
        .find_commit(at)
        .expect("the branch's commit");
    fixture
        .repository
        .branch(name, &commit, false)
        .expect("an existing local branch");
}

/// The production row id for one local branch in the checkout picker.
fn checkout_row(branch: &str) -> String {
    format!("proofread-checkout/refs/heads/{branch}")
}

/// Read the checkout picker's rows once, then dismiss it.
///
/// Preparing before the temporal critical sequence keeps the catalog read out of
/// it: the rows are then drawn from the same catalog by a plain frame, which
/// runs no background work.
fn warm_checkout_picker(cx: &mut TestAppContext, handle: AnyWindowHandle, branch: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Check out branch");
        window.render_frame(cx);
    })
    .expect("open the checkout picker");
    let row = checkout_row(branch);
    settle_until(cx, handle, |window| window.try_find(row.clone()).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
    })
    .expect("dismiss the prepared picker");
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
}

/// Choose a prepared branch through the production command: open it, type the
/// branch to narrow the rows, and confirm with Enter.
///
/// This is the picker's own keyboard path, whose query is focused when the
/// picker opens. Every step draws frames only — no background queue runs — so a
/// save queued just before still has not reached disk when the picker confirms.
fn choose_prepared_checkout(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, branch: &str) {
    support::run_command(window, cx, "Check out branch");
    window.render_frame(cx);
    window.render_frame(cx);
    window.input(branch, cx);
    window.render_frame(cx);
    let row = checkout_row(branch);
    assert!(
        window.try_find(row.clone()).is_some(),
        "the prepared {branch} row is drawn and matches the query"
    );
    assert!(
        window
            .try_find("proofread-checkout/refs/heads/main")
            .is_none(),
        "the query narrowed the picker to the branch to check out"
    );
    window.press("enter", cx);
}

/// Wait, in bounded steps, until the window is gone, rendering while it exists.
fn close_window(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        cx.run_until_parked();
        if cx.windows().is_empty() {
            return;
        }
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the window did not close within 30 s");
}

#[gpui_kit::test]
fn a_close_before_either_the_checkout_or_the_save_finishes_waits_for_both(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    branch_at(&fixture, "review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head_name(fixture.path());
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();

    // Everything that needs background work happens here, before the sequence
    // whose ordering is the subject: the checkout catalog and its rows.
    warm_checkout_picker(cx, handle, "review");
    let state_before =
        std::fs::read_to_string(root.state_file()).expect("the opened repository was saved");
    assert!(
        !state_before.contains("history_width_rem"),
        "no layout has been chosen yet: {state_before}"
    );

    // The critical sequence, uninterrupted by any background drain: the reviewer
    // drags the divider (queueing a save), chooses the branch through the
    // production row (starting the write) and closes the window.
    let mut visual = VisualTestContext::from_window(handle, cx);
    let dragged = visual.update(|window, cx| {
        let divider = window.find(("resizable-handle", 1_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);
        let width = pane_width(window, "proofread-list-column");
        choose_prepared_checkout(window, cx, "review");
        width
    });
    // The confirmation is applied as a deferred effect of the update above, so
    // the running write is observed in the next frame — still without running
    // any background work.
    visual.update(|window, cx| window.render_frame(cx));
    assert!(
        visual.update(|window, _cx| window
            .try_find("proofread-checkout-busy")
            .is_some_and(|busy| busy.visible())),
        "the checkout write is running when the close is asked for"
    );

    // Both owners are outstanding at the close: the native write is busy above,
    // and the layout the pointer just set is not on disk yet — the real state
    // file still has no width, while the workspace shows the dragged one.
    let state_at_close =
        std::fs::read_to_string(root.state_file()).expect("the earlier state is still there");
    assert_eq!(
        state_at_close, state_before,
        "the queued layout has not reached disk when the close is asked for"
    );
    assert!(
        !visual.simulate_close(),
        "the window stays open while the write and the queued save are both outstanding"
    );
    assert_eq!(
        visual.windows().len(),
        1,
        "the window is still there until both participants finish"
    );

    // Neither participant is abandoned: the window goes by itself once both are
    // done, and no second close is asked for.
    close_window(&mut visual.cx, handle);

    // The intended checkout landed, and nothing else in the repository moved.
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "the checkout wrote the branch the reviewer chose"
    );
    assert_ne!(head_before.as_deref(), Some("refs/heads/review"));
    assert_eq!(
        fixture.refs(),
        refs_before,
        "checking out an existing branch created and moved no ref"
    );
    let saved = std::fs::read_to_string(root.state_file()).expect("the state was written");
    assert!(
        saved.contains("history_width_rem"),
        "the queued layout reached disk once the writers ran: {saved}"
    );

    // A fresh root from the same isolated store restores the committed checkout,
    // its actual branch, and the geometry the drag queued before the close.
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    settle_until(&mut restarted, handle, |window| {
        (pane_width(window, "proofread-list-column").as_f32() - dragged.as_f32()).abs() <= 1.
    });
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "restoring performed no checkout of its own"
    );
}

#[gpui_kit::test]
fn a_native_completion_commits_its_actual_context_before_the_window_closes(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let before_main = fixture.watch_checkout(fixture.path());
    let before_linked = fixture.watch_checkout(&linked);
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();
    warm_checkout_picker(cx, handle, "review");

    // The state on file names the main checkout. The branch is occupied by
    // another worktree, so choosing it is the read-only route that opens that
    // worktree: the actual committed context changes to the linked checkout.
    let state_a = std::fs::read_to_string(root.state_file()).expect("the first context was saved");
    assert!(
        state_a.contains(&fixture.path().to_string_lossy().to_string())
            && !state_a.contains(&linked.to_string_lossy().to_string()),
        "the earlier state names the main checkout only: {state_a}"
    );

    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.update(|window, cx| choose_prepared_checkout(window, cx, "review"));
    // The read-only navigation the completion starts is what commits the new
    // context; it is read here as the committed fact, before any close.
    settle_until(&mut visual.cx, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(&mut visual.cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    visual.cx.run_until_parked();
    let state_b = std::fs::read_to_string(root.state_file()).expect("the newer context was saved");
    assert!(
        state_b.contains(&linked.to_string_lossy().to_string()),
        "the completed checkout's actual context — the linked worktree — reached the state \
         before any close: {state_b}"
    );

    // A close now is the platform's, and the next run restores that committed
    // context: the completion's own context was not lost to a close.
    if visual.simulate_close() {
        let _ = visual
            .cx
            .update_window(handle, |_, window, _| window.remove_window());
    }
    close_window(&mut visual.cx, handle);

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    // Neither checkout was moved: opening an occupied branch's worktree is a
    // read, and restoring it is another.
    assert_eq!(fixture.watch_checkout(fixture.path()), before_main);
    assert_eq!(fixture.watch_checkout(&linked), before_linked);
}

#[gpui_kit::test]
fn a_close_before_an_occupied_branch_hands_off_keeps_its_settled_context(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let before_main = fixture.watch_checkout(fixture.path());
    let before_linked = fixture.watch_checkout(&linked);
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    // The store is already flushed with the main checkout, and the picker's rows
    // are read: neither is what this scenario is about.
    cx.run_until_parked();
    warm_checkout_picker(cx, handle, "review");
    let state_a = std::fs::read_to_string(root.state_file()).expect("the main context was saved");
    assert!(
        state_a.contains(&fixture.path().to_string_lossy().to_string())
            && !state_a.contains(&linked.to_string_lossy().to_string()),
        "the state on file names the main checkout only: {state_a}"
    );

    // Choose the occupied branch and close at once, while the write is running.
    // Nothing here waits for the write: the close is what the scenario is about.
    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.update(|window, cx| choose_prepared_checkout(window, cx, "review"));
    visual.update(|window, cx| window.render_frame(cx));
    assert!(
        !visual.simulate_close(),
        "the close waits while the checkout command is still owned"
    );
    assert_eq!(
        visual.windows().len(),
        1,
        "the window is still there while the command settles"
    );

    // The write finishes, the occupancy is resolved by opening that worktree, its
    // actual context is committed and saved, and only then does the window go —
    // by itself.
    close_window(&mut visual.cx, handle);
    let state_b =
        std::fs::read_to_string(root.state_file()).expect("the settled context was saved");
    assert!(
        state_b.contains(&linked.to_string_lossy().to_string()),
        "the settled actual context — the linked worktree — is on file: {state_b}"
    );

    // A fresh root from the same store restores it, and neither checkout moved.
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    assert_eq!(fixture.watch_checkout(fixture.path()), before_main);
    assert_eq!(fixture.watch_checkout(&linked), before_linked);
}

#[gpui_kit::test]
fn a_refused_checkout_still_lets_the_deferred_close_finish(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    branch_at(&fixture, "review", second);
    // The reviewer has unstaged work: the checkout will be refused, and the
    // refusal must clear the busy state so a deferred close can complete.
    std::fs::write(fixture.path().join("notes.txt"), "local work\n").expect("unstaged work");
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    // Three commits, and the unstaged work above them.
    settle_until(cx, handle, |window| row_count(window) == 4);
    cx.run_until_parked();
    warm_checkout_picker(cx, handle, "review");

    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.update(|window, cx| {
        let divider = window.find(("resizable-handle", 1_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);
        choose_prepared_checkout(window, cx, "review");
    });
    assert!(
        !visual.simulate_close(),
        "the close waits while the refusal and the queued save are outstanding"
    );
    close_window(&mut visual.cx, handle);

    // The refused write changed nothing, and the committed context is what the
    // next run restores.
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/main"),
        "the refusal left the checked-out branch alone"
    );
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch main")
    });
}

#[gpui_kit::test]
fn a_failed_state_save_still_lets_the_deferred_close_finish_and_keeps_the_old_state(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt as _;

    let (fixture, _) = history_fixture();
    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();
    let good = std::fs::read_to_string(root.state_file()).expect("the first state was written");

    // The state directory stops accepting writes, and the reviewer then changes
    // the layout and closes.
    let directory = root
        .state_file()
        .parent()
        .expect("the state directory")
        .to_path_buf();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500))
        .expect("make the state directory read-only");

    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.update(|window, cx| {
        let divider = window.find(("resizable-handle", 1_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(160.), start.y), cx);
        window.render_frame(cx);
    });
    assert!(
        !visual.simulate_close(),
        "the close waits for the save that was queued"
    );
    // A save that cannot be written releases the close instead of holding the
    // window for ever.
    close_window(&mut visual.cx, handle);
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
        .expect("restore the state directory's permissions");

    // The state that was already good is still there, and a restart uses it.
    let after = std::fs::read_to_string(root.state_file()).expect("the earlier state survives");
    assert_eq!(
        after, good,
        "the failed write left the previous state intact"
    );
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-titlebar-repository").label()
            == Some(fixture.display_name().as_str())
    });
}

#[gpui_kit::test]
fn a_failed_checkout_publish_lands_its_actual_state_and_lets_the_close_finish(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    branch_at(&fixture, "review", second);
    let before = fixture.snapshot();
    let refs_before = fixture.refs();
    let head_before = fixture.head_name(fixture.path());
    // Another process holds the checkout's own `HEAD` lock, so the write can
    // update the index and the working files but cannot publish the branch. The
    // failure is a real one produced by the production command, not an injected
    // outcome.
    let lock = fixture.repository.path().join("HEAD.lock");
    std::fs::write(&lock, b"").expect("a HEAD lock");

    let root = Root::new();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();
    warm_checkout_picker(cx, handle, "review");

    let mut visual = VisualTestContext::from_window(handle, cx);
    let dragged = visual.update(|window, cx| {
        let divider = window.find(("resizable-handle", 1_usize));
        let start = divider.bounds().center();
        window.drag(start, point(start.x + px(120.), start.y), cx);
        window.render_frame(cx);
        choose_prepared_checkout(window, cx, "review");
        pane_width(window, "proofread-list-column")
    });
    visual.update(|window, cx| window.render_frame(cx));
    assert!(
        visual.update(|window, _cx| window
            .try_find("proofread-checkout-busy")
            .is_some_and(|busy| busy.visible())),
        "the failing write is running when the close is asked for"
    );
    assert!(
        !visual.simulate_close(),
        "the close waits while the write and the queued save are outstanding"
    );
    // The failure clears the busy state, so the deferred close completes instead
    // of holding the window for ever.
    close_window(&mut visual.cx, handle);
    std::fs::remove_file(&lock).ok();

    // The truth of the partial failure: the checkout did not move, and the
    // workspace says the branch it actually holds.
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        head_before.as_deref(),
        "HEAD did not move to a branch the write could not publish"
    );
    assert_eq!(
        fixture.refs(),
        refs_before,
        "the failed write moved and created no ref"
    );
    let after = fixture.snapshot();
    assert_ne!(
        after, before,
        "the permitted partial state is recorded as it is, not papered over"
    );
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch main")
    });
    settle_until(&mut restarted, handle, |window| {
        (pane_width(window, "proofread-list-column").as_f32() - dragged.as_f32()).abs() <= 1.
    });
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        head_before.as_deref(),
        "restoring a partially failed checkout performed no checkout of its own"
    );
}

// ---------------------------------------------------------------------------
// Resuming a review after a restart.
//
// The reviewer compares a feature with its target, reads, writes a private
// finding, and the application goes away: cleanly, or without any close path at
// all. The next run is a second real application context on the same state
// directory, and everything is asserted from what the window shows.
// ---------------------------------------------------------------------------

const LIB_BEFORE: &str = "fn l1() {}\nfn l2() {}\nfn l3() {}\nfn l4() {}\nfn l5() {}\n\
                          fn l6() {}\nfn l7() {}\nfn l8() {}\nfn l9() {}\nfn l10() {}\n";
/// Three separate edits of [`LIB_BEFORE`]: lines 2, 6 and 10.
const LIB_AFTER: &str = "fn l1() {}\nfn l2() -> u8 { 2 }\nfn l3() {}\nfn l4() {}\nfn l5() {}\n\
                         fn l6() -> u8 { 6 }\nfn l7() {}\nfn l8() {}\nfn l9() {}\nfn l10() -> u8 { 10 }\n";

/// ```text
/// root --- main
///      \-- topic (three edits in src/lib.rs, one new file)
/// ```
struct Reading {
    fixture: Fixture,
    main_tip: git2::Oid,
    topic_tip: git2::Oid,
}

impl Reading {
    fn path(&self) -> &Path {
        self.fixture.path()
    }

    /// Commit on `branch` without leaving the checkout of `main`.
    fn commit_on(&self, branch: &str, message: &str, files: &[(&str, &str)]) -> git2::Oid {
        let repository = &self.fixture.repository;
        repository
            .set_head(&format!("refs/heads/{branch}"))
            .expect("move HEAD to the branch");
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("check the branch out");
        let oid = self.fixture.commit(message, files);
        repository
            .set_head("refs/heads/main")
            .expect("return HEAD to main");
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("check main out");
        oid
    }
}

fn reading() -> Reading {
    let fixture = Fixture::empty();
    let main_tip = fixture.commit(
        "Open the workspace",
        &[("src/lib.rs", LIB_BEFORE), ("notes.md", "one\n")],
    );
    branch_at(&fixture, "topic", main_tip);
    let mut reading = Reading {
        fixture,
        main_tip,
        topic_tip: main_tip,
    };
    reading.topic_tip = reading.commit_on(
        "topic",
        "Propose changes",
        &[
            ("src/lib.rs", LIB_AFTER),
            ("src/extra.rs", "pub fn extra() {}\n"),
        ],
    );
    // Another feature of the same target: another review.
    branch_at(&reading.fixture, "extra", main_tip);
    reading.commit_on("extra", "Propose something else", &[("notes.md", "two\n")]);
    reading
}

fn label_of(window: &gpui_kit::Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

/// The workspace document as it stands on disk.
///
/// A test that compares this document must read it: a file that is missing or
/// unreadable is a failed write, so comparing two absent documents would prove
/// nothing about what the workspace recorded.
fn saved_state(root: &Root) -> String {
    std::fs::read_to_string(root.state_file()).expect("the workspace state is on disk")
}

/// Whether the workspace document on disk records a review as open.
///
/// The document is read through the same store the window reads: a file that
/// cannot be trusted is not a record of a review.
fn records_a_review(root: &Root) -> bool {
    proofread_workspace_store::WorkspaceStore::at(root.state_file())
        .load()
        .review()
        .is_some()
}

fn short(oid: &git2::Oid) -> String {
    oid.to_string().chars().take(7).collect()
}

/// Whether some visible element is named exactly `label`.
fn sees(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

fn sees_part(window: &gpui_kit::Window, part: &str) -> bool {
    [
        Role::Group,
        Role::ListItem,
        Role::Button,
        Role::Status,
        Role::Label,
        Role::Alert,
    ]
    .into_iter()
    .flat_map(|role| window.find_all_by_role(role))
    .any(|element| {
        element.visible() && support::name(&element).is_some_and(|label| label.contains(part))
    })
}

/// Put a file where the drafts directory belongs, so the next write of paused
/// words fails as a full or vanished disk does. Returns what was there before.
fn obstruct_drafts(root: &Root) -> Option<PathBuf> {
    let drafts = root.dir.path().join("state/drafts");
    let aside = root.dir.path().join("drafts-aside");
    let kept = if drafts.exists() {
        std::fs::rename(&drafts, &aside).expect("move the drafts aside");
        Some(aside)
    } else {
        None
    };
    std::fs::write(&drafts, b"not a directory").expect("obstruct the drafts");
    kept
}

/// Put the drafts directory back, as the disk recovering would.
fn restore_drafts(root: &Root, aside: Option<PathBuf>) {
    let drafts = root.dir.path().join("state/drafts");
    let _ = std::fs::remove_file(&drafts);
    if let Some(aside) = aside {
        std::fs::rename(aside, &drafts).expect("restore the drafts");
    }
}

/// Everything the drafts directory holds, as one text.
fn drafts_text(root: &Root) -> String {
    let mut parts = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root.dir.path().join("state/drafts")) {
        for entry in entries.flatten() {
            if let Ok(text) = std::fs::read_to_string(entry.path()) {
                parts.push(text);
            }
        }
    }
    parts.sort();
    parts.concat()
}

/// The words in the open finding editor.
fn composer_words(window: &gpui_kit::Window) -> Option<String> {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
        .and_then(|input| input.value().map(str::to_owned))
}

/// Whether the keyboard is in the open finding editor, where the reviewer can
/// change the words they just tried to keep.
fn composer_has_keyboard(window: &gpui_kit::Window) -> bool {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
        .and_then(|input| input.focused())
        .unwrap_or(false)
}

/// Type `words` into the open composer without saving them.
fn write_words(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.update_window(handle, |_, window, cx| window.input(words, cx))
        .expect("type");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

/// Choose `target` and `feature` in the two pickers and wait for the files.
fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    let target_row = format!("proofread-branch-target/refs/heads/{target}");
    settle_until(cx, handle, |window| {
        window.try_find(target_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(target_row.clone(), cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    let feature_row = format!("proofread-branch-feature/refs/heads/{feature}");
    settle_until(cx, handle, |window| {
        window.try_find(feature_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(feature_row.clone(), cx)
    })
    .expect("choose the feature");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").is_some()
            && window.try_find("proofread-branch-title").is_some()
    });
}

/// Open the repository by hand and wait until the branch picker can be used.
fn open_reading_repository(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
    // The keyboard command: a branch review's own layout keeps the history
    // pane, and its Open button, out of the window.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("ctrl-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(path.to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| support::can_compare(window));
}

/// Select the file whose row is named `row`, as a reviewer clicks it.
fn open_file(cx: &mut TestAppContext, handle: AnyWindowHandle, row: &str) {
    cx.update_window(handle, |_, window, cx| {
        let element = window
            .find_all_by_label(row)
            .into_iter()
            .find(|element| element.visible())
            .unwrap_or_else(|| panic!("a visible row named {row}"));
        let center = element.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
    })
    .expect("select the file");
    settle_until(cx, handle, |window| {
        window
            .find_all_by_label(row)
            .iter()
            .any(|element| element.selected() == Some(true))
    });
}

/// Write a private finding with `key` and save it.
fn write_with_keys(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
    if key == "whole change" {
        cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
            .expect("choose the whole change from the Finding menu");
    } else {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press the command's key");
    }
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input(words, cx);
        window.press("ctrl-enter", cx);
    })
    .expect("write and save");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("the editor closes");
}

/// Show the Findings tab, as a reviewer does: click it.
fn open_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .expect("open the Findings tab");
}

fn change_position(window: &gpui_kit::Window) -> String {
    support::change_indicator(window).unwrap_or_default()
}

/// Start the application on `root`, as the next run does.
fn restart(cx: &mut TestAppContext, root: &Root) -> (TestAppContext, AnyWindowHandle) {
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, root);
    (restarted, handle)
}

#[gpui_kit::test]
fn a_restart_resumes_the_branch_review_where_it_was_left(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    cx.update_window(handle, |_, window, cx| {
        support::open_comparison(window, cx);
        window.click("proofread-branch-mode/tip-to-tip", cx)
    })
    .expect("read tip to tip");
    settle_until(cx, handle, |window| {
        window.find("proofread-branch-mode/tip-to-tip").checked() == Some(true)
            && label_of(window, "proofread-file-indicator").is_some()
    });
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "n");
    press(cx, handle, "n");
    write_with_keys(cx, handle, "shift-c", "The third edit needs a test");
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 3 of 3"));
    })
    .expect("the reviewer is on the third change");
    cx.run_until_parked();

    // The application goes away with no close path at all: the first window is
    // never closed, and the next run starts from what reached the disk.
    let (mut restarted, handle) = restart(cx, &root);

    // Nothing is chosen again: the same comparison, mode, file and change.
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && change_position(window).starts_with("Change 3 of 3")
    });
    restarted
        .update_window(handle, |_, window, cx| {
            support::open_comparison(window, cx);
            assert_eq!(
                window.find("proofread-branch-mode/tip-to-tip").checked(),
                Some(true),
                "the mode the reviewer chose"
            );
            assert_eq!(
                label_of(window, "proofread-branch-target").as_deref(),
                Some(format!("Target main · {}", short(&reading.main_tip)).as_str())
            );
            assert!(
                sees(window, "Modified: src/lib.rs, 1 finding"),
                "the file the reviewer was reading is selected with its finding"
            );
            assert!(
                window
                    .find_all_by_label("Modified: src/lib.rs, 1 finding")
                    .iter()
                    .any(|row| row.selected() == Some(true))
            );
            assert!(sees(window, "Findings · 1"), "the draft is open again");
        })
        .expect("the resumed review");
}

/// The reviewer's choices of how to read, and the place in the review, after a
/// restart: in one scroll and in one file at a time, unified and split.
#[gpui_kit::test]
fn a_restart_restores_how_the_reviewer_reads_and_the_place_in_both_modes(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::is_chosen(window, "proofread-files-view-continuous")
                && support::is_chosen(window, "proofread-diff-layout-unified"),
            "in one scroll and unified until the reviewer chooses"
        );
    })
    .expect("the defaults");
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "n");
    press(cx, handle, "n");
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 3 of 3"));
    })
    .expect("the third change, in one scroll");
    cx.run_until_parked();

    // One scroll: the place is restored.
    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && change_position(window).starts_with("Change 3 of 3")
    });

    // The reviewer chooses one file at a time and a split diff.
    restarted
        .update_window(handle, |_, window, cx| {
            support::read_single_file(window, cx);
            support::choose_reading(window, cx, "proofread-diff-layout-split");
            window.render_frame(cx);
        })
        .expect("choose");
    restarted.run_until_parked();

    // One file at a time: the place and both choices are restored.
    let (mut again, handle) = restart(&mut restarted, &root);
    settle_until(&mut again, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && change_position(window).starts_with("Change 3 of 3")
    });
    again
        .update_window(handle, |_, window, _| {
            assert!(
                support::is_chosen(window, "proofread-files-view-single")
                    && support::is_chosen(window, "proofread-diff-layout-split"),
                "the choices outlive the restart"
            );
        })
        .expect("the choices after a restart");

    // And they are the reviewer's, not the review's: another review has them.
    compare(&mut again, handle, "main", "extra");
    again
        .update_window(handle, |_, window, _| {
            assert!(
                support::is_chosen(window, "proofread-files-view-single")
                    && support::is_chosen(window, "proofread-diff-layout-split"),
                "another review is read the same way"
            );
        })
        .expect("another review");
}

/// A narrow window draws the diff unified, and neither that nor anything else the
/// narrow window does writes Unified over the reviewer's choice.
#[gpui_kit::test]
fn a_narrow_window_draws_unified_and_never_writes_that_as_the_choice(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(900.)),
    );
    compare(cx, handle, "main", "topic");
    cx.update_window(handle, |_, window, cx| {
        support::choose_reading(window, cx, "proofread-diff-layout-split");
        window.render_frame(cx);
    })
    .expect("choose split");
    cx.run_until_parked();
    // The window narrows: the diff is unified, and the choice is as it was.
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-diff-layout-unified").is_none());
        window.click("proofread-narrow-overflow", cx);
        window.render_frame(cx);
        let split = window
            .find_all_by_label("Split, when the window is wider")
            .into_iter()
            .find(|entry| entry.visible())
            .expect("the menu keeps the choice and says why it is not drawn");
        assert_eq!(split.checked(), Some(true), "Split is still the choice");
        // Another choice made from the menu is written with the whole of them:
        // this is the write that could have saved Unified.
        let single = window
            .find_all_by_label("Single file")
            .into_iter()
            .find(|entry| entry.visible())
            .expect("Single file");
        let center = single.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .expect("choose Single file in the narrow window");
    cx.run_until_parked();
    // A restart in a wide window finds Split, and Single file with it.
    let (mut restarted, handle) = restart(cx, &root);
    restarted.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(900.)),
    );
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(
                support::is_chosen(window, "proofread-diff-layout-split")
                    && support::is_chosen(window, "proofread-files-view-single"),
                "the narrow window did not save Unified"
            );
        })
        .expect("the choices after a restart");
    // And widening the same window brings the split diff back.
    let (mut again, handle) = restart(&mut restarted, &root);
    again.simulate_window_resize(handle, minimum);
    settle_until(&mut again, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
    });
    again.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(900.)),
    );
    again.run_until_parked();
    again
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(
                support::is_chosen(window, "proofread-diff-layout-split"),
                "wide again: the remembered Split is back"
            );
        })
        .expect("widened");
}

#[gpui_kit::test]
fn a_restart_resumes_the_review_with_the_files_the_reviewer_marked_reviewed(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you")
        );
    })
    .expect("one file is marked");
    cx.run_until_parked();

    // No close path at all: the next run starts from what reached the disk.
    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-files-coverage").is_some()
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-files-coverage").as_deref(),
                Some("1 of 2 reviewed · 1 by you"),
                "the resumed review shows the same total"
            );
            assert!(sees(window, "Modified: src/lib.rs, reviewed"));
        })
        .expect("the resumed review keeps its marks");
}

/// A review of `main` and `topic` with a finding on its first file and the
/// reader on the second change, left without a close path.
fn read_topic(cx: &mut TestAppContext, root: &Root, reading: &Reading) -> AnyWindowHandle {
    let handle = open_app(cx, root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "n");
    write_with_keys(cx, handle, "shift-c", "Check the second edit");
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 2 of 3"));
    })
    .expect("the reviewer is on the second change");
    cx.run_until_parked();
    handle
}

/// Wait for the resumed review to be on screen at the second change.
fn settle_on_second_change(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && change_position(window).starts_with("Change 2 of 3")
    });
}

#[gpui_kit::test]
fn a_branch_that_moved_while_the_app_was_closed_is_still_read_at_the_pinned_revisions(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    read_topic(cx, &root, &reading);

    // While the application is not running the feature gains a commit, and the
    // target moves too.
    let moved = reading.commit_on(
        "topic",
        "Rewrite the library",
        &[
            ("src/lib.rs", "fn rewritten() {}\n"),
            ("src/new.rs", "pub fn n() {}\n"),
        ],
    );
    let landed = reading.commit_on("main", "Move the target", &[("notes.md", "three\n")]);

    let (mut restarted, handle) = restart(cx, &root);
    settle_on_second_change(&mut restarted, handle);
    // Resumed at the pinned revisions, the review still tells the reviewer what
    // moved while it was closed, and changes nothing on screen to say so.
    let expected = format!(
        "The feature branch moved: {} → {} (1 new commit) · The target branch moved: {} → {} (1 new commit)",
        short(&reading.topic_tip),
        short(&moved),
        short(&reading.main_tip),
        short(&landed)
    );
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-revision-notice").as_deref() == Some(expected.as_str())
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-branch-feature").as_deref(),
                Some(format!("Feature topic · {}", short(&reading.topic_tip)).as_str()),
                "the feature is read at the revision that was pinned"
            );
            assert_ne!(short(&moved), short(&reading.topic_tip));
            assert_eq!(
                label_of(window, "proofread-branch-target").as_deref(),
                Some(format!("Target main · {}", short(&reading.main_tip)).as_str()),
                "the target too"
            );
            assert_eq!(
                label_of(window, "proofread-file-indicator").as_deref(),
                Some("File 2 of 2"),
                "the files are the ones that were read, not the rewritten ones"
            );
            assert!(
                window.try_find("proofread-file-name-filter").is_some(),
                "the Files tab is the one showing, so its rows can be looked through"
            );
            assert!(!sees(window, "Added: src/new.rs"));
            assert!(sees(window, "Findings · 1"));
        })
        .expect("the resumed review");
}

/// Rewrite the saved review of the workspace file with `edit`, as a run of
/// another build would have left it.
fn edit_saved_review(root: &Root, edit: impl FnOnce(&mut serde_json::Value)) {
    let path = root.state_file();
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("the state file"))
            .expect("the state file is JSON");
    edit(document.get_mut("review").expect("a saved review"));
    std::fs::write(&path, serde_json::to_vec_pretty(&document).expect("JSON"))
        .expect("write the state file");
}

/// A branch review narrowed to what is new since the last read reopens narrowed
/// after a restart: the scope is part of the review's window state.
#[gpui_kit::test]
fn a_scoped_branch_review_reopens_scoped_after_a_restart(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    cx.run_until_parked();
    // What *New since your last review* does: Update review, then the scope.
    let later = reading.commit_on("topic", "Add a later file", &[("later.md", "later\n")]);
    support::run_command_via(cx, handle, "Check for a newer revision");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-notice").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx)
    })
    .expect("update the review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-scope/new").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-scope/new", cx)
    })
    .expect("only what is new");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
    });

    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window
            .try_find("proofread-review-scope/new")
            .is_some_and(|new| new.checked() == Some(true))
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-review-scope/new").as_deref(),
                Some("New since your last read (1 commit)")
            );
            assert_eq!(
                label_of(window, "proofread-branch-feature").as_deref(),
                Some(format!("Feature topic · {}", short(&later)).as_str()),
                "the review itself is the whole branch at its tip"
            );
            assert!(sees_part(window, "later.md"));
            assert!(!sees_part(window, "src/extra.rs"), "nothing read before");
        })
        .expect("the scoped review");
}

/// A separate since-review saved by the earlier build, pinned from the old
/// head's id, still opens: no new ones are made, and old ones are not lost.
#[gpui_kit::test]
fn a_since_review_saved_by_the_earlier_build_still_opens(cx: &mut TestAppContext) {
    let reading = reading();
    let first = reading.topic_tip;
    reading.commit_on("topic", "Add a later file", &[("later.md", "later\n")]);
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    cx.run_until_parked();
    edit_saved_review(&root, |review| {
        let branch = &mut review["branch"];
        branch["target"] = serde_json::json!({
            "name": first.to_string(),
            "id": first.to_string(),
        });
        branch["on"] = serde_json::json!("topic");
        branch["shape"] = serde_json::json!({ "kind": "since", "reviewed_on": "9 Dec" });
        review["place"] = serde_json::Value::Null;
    });

    let (mut restarted, handle) = restart(cx, &root);
    let title = "New on topic";
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-branch-title").as_deref() == Some(title)
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees_part(window, "later.md"));
            assert!(
                window.try_find("proofread-review-scope/new").is_none(),
                "a review pinned from an id has no scope to offer"
            );
        })
        .expect("the earlier since-review");
}

#[gpui_kit::test]
fn a_clean_close_resumes_the_same_place_in_a_smaller_window(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = read_topic(cx, &root, &reading);
    let mut visual = VisualTestContext::from_window(handle, cx);
    assert!(
        visual.simulate_close(),
        "a saved draft and a settled state never hold a close back"
    );
    // The platform goes on to remove the window the guard let go.
    visual.update(|window, _| window.remove_window());
    wait_until_closed(&mut visual, handle);

    let (mut restarted, handle) = restart(cx, &root);
    // A different window size from the one the review was left in.
    restarted.simulate_window_resize(handle, gpui_kit::size(px(820.), px(640.)));
    settle_on_second_change(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-file-indicator").as_deref(),
                Some("File 2 of 2")
            );
            assert!(
                window
                    .find_all_by_label("Current change")
                    .iter()
                    .any(|marker| marker.visible()),
                "the second change is marked and in view at this size"
            );
        })
        .expect("the resumed review");
}

/// Every draft file the application kept, with its bytes.
fn drafts_of(root: &Root) -> Vec<(PathBuf, Vec<u8>)> {
    let mut drafts: Vec<(PathBuf, Vec<u8>)> =
        std::fs::read_dir(root.dir.path().join("state").join("drafts"))
            .map(|entries| {
                entries
                    .map(|entry| {
                        let path = entry.expect("a draft entry").path();
                        let bytes = std::fs::read(&path).expect("a draft file");
                        (path, bytes)
                    })
                    .collect()
            })
            .unwrap_or_default();
    drafts.sort();
    drafts
}

/// What a reviewer sees of a review that cannot be reopened: the alert, the
/// words in it, and the saved finding in the draft, which stays reachable.
fn assert_cannot_reopen(window: &gpui_kit::Window, reason: &str) {
    let alert = label_of(window, "proofread-resume-problem")
        .expect("the review that cannot be reopened is named");
    assert!(
        alert.starts_with("Could not reopen the review you were reading: main..topic"),
        "what was being reviewed comes first: {alert}"
    );
    assert!(alert.contains(reason), "why it cannot be shown: {alert}");
    assert!(
        alert.contains("Your private findings for it are still saved on this device."),
        "the draft is said to be safe: {alert}"
    );
    assert!(
        window.try_find("proofread-resume-retry").is_some(),
        "a retry"
    );
    assert!(
        sees(window, "1 finding saved on this device"),
        "the draft is listed with the alert"
    );
    assert!(
        sees_part(window, "file src/lib.rs: Check the second edit"),
        "the saved finding is readable without the diff"
    );
    assert!(
        sees_part(window, "Written against"),
        "with the context it was written against"
    );
}

#[gpui_kit::test]
fn a_repository_that_is_gone_is_said_and_the_draft_stays_readable_and_untouched(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let (other, _) = history_fixture();
    let root = Root::new();
    read_topic(cx, &root, &reading);
    let draft = drafts_of(&root);
    assert_eq!(draft.len(), 1);
    let location = reading.path().to_path_buf();
    drop(reading);
    assert!(!location.exists(), "the repository is gone");

    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-resume-problem").is_some()
            && sees(window, "1 finding saved on this device")
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert_cannot_reopen(window, "could not be opened as a Git repository");
        })
        .expect("the notice");

    // The workspace is usable: another repository opens, and the old review is
    // no longer being brought back.
    restarted
        .update_window(handle, |_, window, cx| {
            open_repository(window, cx, other.path());
        })
        .expect("open another repository");
    settle_until(&mut restarted, handle, |window| {
        row_count(window) == 3 && window.try_find("proofread-resume-problem").is_none()
    });
    assert_eq!(drafts_of(&root), draft, "the draft was never touched");
}

#[gpui_kit::test]
fn a_revision_that_no_longer_exists_is_said_and_trying_again_reads_it_once_it_is_back(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    read_topic(cx, &root, &reading);
    let draft = drafts_of(&root);

    // The feature's pinned tip is gone from the object database, as after a
    // force-push and a garbage collection.
    let id = reading.topic_tip.to_string();
    let object = reading
        .path()
        .join(".git/objects")
        .join(&id[..2])
        .join(&id[2..]);
    let aside = root.dir.path().join("topic-tip.object");
    std::fs::rename(&object, &aside).expect("remove the loose commit");

    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-resume-problem").is_some()
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert_cannot_reopen(
                window,
                &format!("({}) could not be read", short(&reading.topic_tip)),
            );
            assert!(
                label_of(window, "proofread-resume-problem")
                    .unwrap_or_default()
                    .contains(&short(&reading.topic_tip)),
                "the revision that cannot be read is named"
            );
        })
        .expect("the notice");
    assert_eq!(drafts_of(&root), draft, "the draft is intact");

    // The revision is back; trying again reads the same review at the same place.
    std::fs::rename(&aside, &object).expect("restore the commit");
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-resume-retry", cx)
        })
        .expect("try again");
    settle_on_second_change(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-resume-problem").is_none());
            assert!(sees(window, "Findings · 1"));
        })
        .expect("the review is back");
}

#[gpui_kit::test]
fn a_torn_write_or_stray_partial_file_never_costs_the_state_that_was_saved(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    read_topic(cx, &root, &reading);

    // A write that died half way leaves a partial sibling; the file that was
    // renamed into place earlier is untouched.
    let torn = root
        .state_file()
        .with_file_name(".workspace.json.4242.0.tmp");
    std::fs::write(&torn, b"{\"version\":2,\"review\":{\"bra").expect("a torn temporary file");
    let drafts = root.dir.path().join("state/drafts/.stray.4242.1.tmp");
    std::fs::write(&drafts, b"{\"version\":1,\"fi").expect("a torn draft temporary file");

    let (mut restarted, handle) = restart(cx, &root);
    settle_on_second_change(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees(window, "Findings · 1"));
        })
        .expect("the resumed review");
}

#[gpui_kit::test]
fn a_damaged_state_file_starts_empty_and_the_draft_is_still_found_again(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    read_topic(cx, &root, &reading);
    std::fs::write(root.state_file(), b"{ not the state").expect("damage the state");

    // Nothing is resumed, and the reviewer opens the review by hand: the draft
    // that was saved beside the state is still there.
    let (mut restarted, handle) = restart(cx, &root);
    open_reading_repository(&mut restarted, handle, reading.path());
    compare(&mut restarted, handle, "main", "topic");
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees(window, "Findings · 1"));
        })
        .expect("the draft");
}

#[gpui_kit::test]
fn drafts_of_separate_reviews_stay_distinct_across_restarts(cx: &mut TestAppContext) {
    let first = reading();
    let second = reading();
    let root = Root::new();

    // Review A: main..topic of the first repository, with a finding.
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, first.path());
    compare(cx, handle, "main", "topic");
    write_with_keys(cx, handle, "whole change", "About A");
    // Review B: another feature of the same repository.
    compare(cx, handle, "main", "extra");
    write_with_keys(cx, handle, "whole change", "About B");
    // Review C: the same branch names in another repository.
    open_reading_repository(cx, handle, second.path());
    compare(cx, handle, "main", "topic");
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, "Findings · 0"),
            "the same names in another repository start a draft of their own"
        );
    })
    .expect("a fresh draft");
    write_with_keys(cx, handle, "whole change", "About C");
    cx.run_until_parked();
    assert_eq!(drafts_of(&root).len(), 3, "one draft file per review");

    // The next run resumes C, and shows only C's finding.
    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some() && sees(window, "Findings · 1")
    });
    open_draft(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees_part(window, "About C"));
            assert!(!sees_part(window, "About A") && !sees_part(window, "About B"));
        })
        .expect("review C");

    // Opening B shows B's, and A's is A's again after the next restart.
    open_reading_repository(&mut restarted, handle, first.path());
    compare(&mut restarted, handle, "main", "extra");
    open_draft(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees_part(window, "About B"));
            assert!(!sees_part(window, "About A") && !sees_part(window, "About C"));
        })
        .expect("review B");
    compare(&mut restarted, handle, "main", "topic");
    restarted.run_until_parked();

    let (mut again, handle) = restart(&mut restarted, &root);
    settle_until(&mut again, handle, |window| {
        window.try_find("proofread-branch-title").is_some() && sees(window, "Findings · 1")
    });
    open_draft(&mut again, handle);
    again
        .update_window(handle, |_, window, _| {
            assert!(sees_part(window, "About A"));
            assert!(!sees_part(window, "About B") && !sees_part(window, "About C"));
        })
        .expect("review A");
}

#[gpui_kit::test]
fn closing_with_words_still_being_typed_does_not_ask_and_keeps_them(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = read_topic(cx, &root, &reading);
    // A second finding is being typed and has not been saved.
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("open the composer on the whole change");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Half a thought", cx);
    })
    .expect("type");
    let mut visual = VisualTestContext::from_window(handle, cx);
    assert!(
        visual.simulate_close(),
        "words that are kept with the draft hold nothing back: the close does not wait"
    );
    cx.update_window(handle, |_, window, _| window.remove_window())
        .expect("close the window the workspace allowed");
    wait_until_closed(&mut visual, handle);

    let (mut restarted, handle) = restart(cx, &root);
    settle_on_second_change(&mut restarted, handle);
    open_draft(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(
                sees(window, "Findings · 1"),
                "the words were never a finding"
            );
            assert!(
                sees(window, "A draft finding on the whole change is waiting"),
                "but the whole change says that they wait"
            );
        })
        .expect("the first finding, and the words waiting");
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-whole-change-continue", cx)
        })
        .expect("continue the draft");
    restarted.run_until_parked();
    restarted
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let input = window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .find(|input| input.label() == Some("Finding text"))
                .expect("the composer offers the words again");
            assert_eq!(input.value(), Some("Half a thought"));
        })
        .expect("offered again");
}

// ---------------------------------------------------------------------------
// A pull request opened by address is resumed through the provider, at the
// revisions that were read.
// ---------------------------------------------------------------------------

use proofread_github_standin::{Discussion, GitHub, PrFile, PullRequest, ReviewComment};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";
const MOVED_HEAD_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn pull_request_at(head_sha: &'static str, new: &'static str) -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: None,
        base_ref: "main",
        base_sha: BASE_SHA,
        head_ref: "pr-reader",
        head_sha,
        merge_base_sha: MERGE_BASE_SHA,
        files: vec![PrFile {
            path: "src/lib.rs",
            previous: None,
            status: "modified",
            old: Some(LIB_BEFORE),
            new: Some(new),
        }],
    }
}

fn pull_request() -> PullRequest {
    pull_request_at(HEAD_SHA, LIB_AFTER)
}

/// What people have already said on the fixture pull request: one thread on
/// its first change.
fn pull_request_discussion() -> Discussion {
    Discussion {
        review_comments: vec![ReviewComment {
            id: 1001,
            in_reply_to: None,
            path: "src/lib.rs",
            line: Some(2),
            original_line: 2,
            side: "RIGHT",
            commit: HEAD_SHA,
            original_commit: HEAD_SHA,
            subject: "line",
            author: "grace",
            body: "Why a number here?",
            created_at: "2026-01-02T03:04:05Z",
        }],
        conversation: Vec::new(),
        reviews: Vec::new(),
    }
}

impl Root {
    /// Sources with the bundled GitHub provider pointed at `api`.
    fn github_sources(&self, api: &str) -> ExtensionSources {
        self.sources()
            .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"))
            .with_forge_api_base("github", api.to_owned())
    }
}

fn open_app_with(
    cx: &mut TestAppContext,
    root: &Root,
    sources: ExtensionSources,
) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::State(sources, Some(root.store())));
    handle
}

/// Open the pull request by its address and wait for its files.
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
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").is_some()
    });
}

/// Read the pull request to its second change and write a finding.
fn read_pull_request(cx: &mut TestAppContext, root: &Root, github: &GitHub) -> AnyWindowHandle {
    let handle = open_app_with(cx, root, root.github_sources(&github.url()));
    open_pull_request(cx, handle);
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "enter");
    press(cx, handle, "n");
    write_with_keys(cx, handle, "shift-c", "Check the second edit");
    cx.update_window(handle, |_, window, _| {
        assert!(change_position(window).starts_with("Change 2 of 3"));
    })
    .expect("the reviewer is on the second change");
    cx.run_until_parked();
    handle
}

fn restart_pull_request(
    cx: &mut TestAppContext,
    root: &Root,
    api: &str,
) -> (TestAppContext, AnyWindowHandle) {
    let mut restarted = cx.new_app();
    let handle = open_app_with(&mut restarted, root, root.github_sources(api));
    (restarted, handle)
}

#[gpui_kit::test]
fn a_restart_resumes_a_pull_request_at_its_pinned_revisions_with_get_requests_only(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let root = Root::new();
    read_pull_request(cx, &root, &github);
    github.clear_received();

    let (mut restarted, handle) = restart_pull_request(cx, &root, &github.url());
    settle_until(&mut restarted, handle, |window| {
        change_position(window).starts_with("Change 2 of 3")
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(
                window
                    .find_all_by_label("Modified: src/lib.rs, 1 finding")
                    .iter()
                    .any(|row| row.selected() == Some(true)),
                "the file that was being read"
            );
            assert!(sees(window, "Findings · 1"));
            assert!(window.try_find("proofread-resume-problem").is_none());
        })
        .expect("the resumed pull request");
    let received = github.received();
    assert!(
        received.iter().all(|request| request.method == "GET"),
        "resuming only reads: {received:?}"
    );
    assert!(
        received
            .iter()
            .any(|request| request.target.contains(&format!("{BASE_SHA}...{HEAD_SHA}"))),
        "the comparison of the pinned revisions was requested: {received:?}"
    );
}

#[gpui_kit::test]
fn a_pull_request_that_moved_while_closed_is_still_read_at_the_pinned_revisions(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let root = Root::new();
    read_pull_request(cx, &root, &github);

    // The head moves on and its files change while the application is closed.
    github.advance(pull_request_at(MOVED_HEAD_SHA, "fn rewritten() {}\n"));
    github.clear_received();

    let (mut restarted, handle) = restart_pull_request(cx, &root, &github.url());
    settle_until(&mut restarted, handle, |window| {
        change_position(window).starts_with("Change 2 of 3")
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees(window, "Findings · 1"));
            assert!(
                !visible_text(window, "fn rewritten() {}"),
                "the moved head is not shown"
            );
        })
        .expect("the resumed pull request");
    let received = github.received();
    let asked = |part: &str| received.iter().any(|request| request.target.contains(part));
    assert!(asked(&format!("{BASE_SHA}...{HEAD_SHA}")), "{received:?}");
    assert!(asked(&format!("ref={HEAD_SHA}")), "{received:?}");
    assert!(
        !received
            .iter()
            .filter(|request| !request.target.contains("/pulls/"))
            .any(|request| request.target.contains(MOVED_HEAD_SHA)),
        "no comparison or file was read at the moved head: {received:?}"
    );
    assert!(received.iter().all(|request| request.method == "GET"));
}

/// Whether some visible element shows `text` somewhere in its label.
fn visible_text(window: &gpui_kit::Window, text: &str) -> bool {
    sees_part(window, text)
}

#[gpui_kit::test]
fn a_pull_request_that_cannot_be_fetched_is_said_and_the_draft_stays_readable(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let root = Root::new();
    read_pull_request(cx, &root, &github);
    let draft = drafts_of(&root);
    drop(github);

    // Offline: nothing answers at the address the provider is pointed at.
    let offline = format!("http://{}", proofread_github_standin::refused_address());
    let (mut restarted, handle) = restart_pull_request(cx, &root, &offline);
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-resume-problem")
            .is_some_and(|alert| alert.contains("Couldn't reach GitHub"))
    });
    restarted
        .update_window(handle, |_, window, _| {
            let alert = label_of(window, "proofread-resume-problem").unwrap_or_default();
            assert!(
                alert.starts_with(
                    "Could not reopen the review you were reading: Add the pull request reader \
                     (https://github.com/octo/proofread/pull/12), pinned at b0a1c2d → 9f8e7d6."
                ),
                "what was being reviewed: {alert}"
            );
            assert!(
                alert.contains("Check your connection and try again."),
                "{alert}"
            );
            assert!(window.try_find("proofread-resume-retry").is_some());
            assert!(sees(window, "1 finding saved on this device"));
            assert!(
                sees_part(window, "file src/lib.rs: Check the second edit"),
                "the saved finding is readable without the diff"
            );
        })
        .expect("the notice");
    assert_eq!(drafts_of(&root), draft, "the draft is untouched");

    // The service is back at the same address: trying again reads the pinned
    // revisions and returns to the same place.
    let address = offline.trim_start_matches("http://").to_owned();
    let back = GitHub::serving_at(&address, [pull_request()]);
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-resume-retry", cx)
        })
        .expect("try again");
    settle_until(&mut restarted, handle, |window| {
        change_position(window).starts_with("Change 2 of 3")
            && window.try_find("proofread-resume-problem").is_none()
    });
    assert!(
        back.received()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[gpui_kit::test]
fn a_private_pull_request_asks_for_an_account_on_resume_and_returns_once_it_is_connected(
    cx: &mut TestAppContext,
) {
    let token = "ghp_resume_token";
    let github = GitHub::serving([pull_request()])
        .require_token(token, proofread_github_standin::Hidden::AsUnauthorized);
    let root = Root::new();
    // The first run had the account connected, as the reviewer's own does.
    let handle = open_app_with(cx, &root, root.github_sources(&github.url()));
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
    settle_until(cx, handle, |window| {
        window.try_find("proofread-forge-connect").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-forge-connect", cx);
        window.render_frame(cx);
        window.input(token, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("connect the account");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").is_some()
    });
    open_file(cx, handle, "Modified: src/lib.rs");
    write_with_keys(cx, handle, "shift-c", "Check the second edit");
    cx.run_until_parked();

    // The account is rejected later (the token was revoked): resuming says so.
    // The service answers at the same address, since an account is kept for
    // the origin it was connected for and is sent nowhere else.
    let address = github.url().trim_start_matches("http://").to_owned();
    github.stop();
    let revoked = GitHub::serving_at(&address, [pull_request()])
        .require_token("another", proofread_github_standin::Hidden::AsUnauthorized);
    let (mut restarted, handle) = restart_pull_request(cx, &root, &revoked.url());
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-resume-problem")
            .is_some_and(|alert| alert.contains("refused the connected account"))
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-resume-connect").is_some());
            assert!(sees(window, "1 finding saved on this device"));
        })
        .expect("the notice");
}

#[gpui_kit::test]
fn the_drafts_of_two_pull_requests_stay_apart_across_restarts(cx: &mut TestAppContext) {
    let mut second = pull_request_at(MOVED_HEAD_SHA, LIB_AFTER);
    second.number = 13;
    let github = GitHub::serving([pull_request(), second]);
    let root = Root::new();
    let handle = open_app_with(cx, &root, root.github_sources(&github.url()));
    let open_by_address = |cx: &mut TestAppContext, url: &str| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("ctrl-shift-p", cx);
            window.render_frame(cx);
            window.input(url, cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .expect("open the pull request");
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-file-indicator").is_some()
        });
    };
    cx.run_until_parked();
    open_by_address(cx, PR_URL);
    write_with_keys(cx, handle, "whole change", "About twelve");
    open_by_address(cx, "https://github.com/octo/proofread/pull/13");
    write_with_keys(cx, handle, "whole change", "About thirteen");
    cx.run_until_parked();

    // The next run is in the second one, and only its finding is there.
    let (mut restarted, handle) = restart_pull_request(cx, &root, &github.url());
    settle_until(&mut restarted, handle, |window| {
        sees(window, "Findings · 1")
    });
    open_draft(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees_part(window, "About thirteen"));
            assert!(!sees_part(window, "About twelve"));
        })
        .expect("the second pull request");
}

/// The draft of pull request 12 as a build from before the draft store moved
/// crates wrote it: the file name is that build's digest of the review's key,
/// and the bytes are what it saved for one file finding. Both are spelled out
/// here, not produced or located by the current store.
const SEEDED_DRAFT_NAME: &str = "18159c94cadc4c4259e1c8a75df26533.json";
const SEEDED_DRAFT: &str = r#"{
  "version": 1,
  "source": "forge/github",
  "review": "forge/github/review/octo/proofread#12",
  "next": 2,
  "findings": [
    {
      "id": "finding-1",
      "text": "Seeded before the move",
      "against": {
        "comparison": "forge/github/comparison/octo/proofread#12@b0a1c2d3e4f5..9f8e7d6c5b4a",
        "original": "forge/github/comparison/octo/proofread#12@b0a1c2d3e4f5..9f8e7d6c5b4a/original/5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
        "modified": "forge/github/comparison/octo/proofread#12@b0a1c2d3e4f5..9f8e7d6c5b4a/modified/9f8e7d6c5b4a39281706f5e4d3c2b1a099887766",
        "base": "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
        "head": "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766"
      },
      "target": {
        "kind": "file",
        "file": {
          "file": "src/lib.rs",
          "path": "src/lib.rs",
          "old_path": null
        }
      }
    }
  ]
}"#;
const SEEDED_REPLIES_NAME: &str = "18159c94cadc4c4259e1c8a75df26533.replies.json";
const SEEDED_REPLIES: &str = r#"{
  "version": 1,
  "source": "forge/github",
  "review": "forge/github/review/octo/proofread#12",
  "replies": {
    "github/1001": "An unsent reply"
  }
}"#;

/// A `drafts/` tree written before the draft store moved crates, seeded at the
/// literal location beside `workspace.json`, is read for its review, and a
/// later save goes to the same file and leaves its replies sidecar alone.
#[gpui_kit::test]
fn a_draft_saved_before_the_store_moved_is_restored_and_updated_in_place(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let root = Root::new();
    let drafts = root.dir.path().join("state/drafts");
    std::fs::create_dir_all(&drafts).expect("the drafts directory");
    let draft = drafts.join(SEEDED_DRAFT_NAME);
    let replies = drafts.join(SEEDED_REPLIES_NAME);
    std::fs::write(&draft, SEEDED_DRAFT).expect("seed the old draft");
    std::fs::write(&replies, SEEDED_REPLIES).expect("seed the old replies");

    let handle = open_app_with(cx, &root, root.github_sources(&github.url()));
    open_pull_request(cx, handle);
    settle_until(cx, handle, |window| sees(window, "Findings · 1"));
    open_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(sees_part(window, "Seeded before the move"));
    })
    .expect("the seeded finding");

    write_with_keys(cx, handle, "whole change", "Written after the move");
    cx.run_until_parked();
    let text = std::fs::read_to_string(&draft).expect("the same draft file");
    assert!(
        text.contains("Seeded before the move") && text.contains("Written after the move"),
        "the save went to the seeded file: {text}"
    );
    assert_eq!(
        std::fs::read_to_string(&replies).expect("the replies sidecar"),
        SEEDED_REPLIES,
        "saving the draft leaves its replies alone"
    );
    let names: Vec<String> = drafts_of(&root)
        .into_iter()
        .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|name| name.starts_with("18159c94cadc4c4259e1c8a75df26533.")),
        "no second draft of the review appeared: {names:?}"
    );
}

#[gpui_kit::test]
fn a_restart_after_an_update_shows_the_same_carried_and_flagged_coverage(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    compare(cx, handle, "main", "topic");
    open_file(cx, handle, "Modified: src/lib.rs");
    press(cx, handle, "r");
    open_file(cx, handle, "Added: src/extra.rs");
    press(cx, handle, "r");

    // The feature is edited in the library only.
    reading.commit_on(
        "topic",
        "Rewrite the library",
        &[("src/lib.rs", "fn rewritten() {}\n")],
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-notice").is_some()
    });
    press(cx, handle, "ctrl-shift-u");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-notice").is_none()
            && label_of(window, "proofread-update-summary").is_some()
    });
    let flagged = "Modified: src/lib.rs, changed since your last read, needs another look: \
                   its final content changed since it was marked";
    let (summary, total) = cx
        .update_window(handle, |_, window, _| {
            assert!(sees(window, flagged));
            assert!(sees(window, "Added: src/extra.rs, reviewed"));
            (
                label_of(window, "proofread-update-summary").expect("the summary"),
                label_of(window, "proofread-files-coverage").expect("the total"),
            )
        })
        .expect("flagged after the update");
    assert_eq!(total, "1 of 2 reviewed · 1 by you · 1 needs another look");
    assert!(
        summary.contains("1 file you had reviewed changed and needs another look"),
        "{summary}"
    );
    cx.run_until_parked();

    // No close path at all: the next run starts from what reached the disk.
    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-files-coverage").is_some()
            && label_of(window, "proofread-update-summary").is_some()
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(sees(window, flagged), "the same row states");
            assert!(sees(window, "Added: src/extra.rs, reviewed"));
            assert_eq!(
                label_of(window, "proofread-files-coverage").as_deref(),
                Some(total.as_str())
            );
            assert_eq!(
                label_of(window, "proofread-update-summary").as_deref(),
                Some(summary.as_str()),
                "the same summary, coverage words included"
            );
        })
        .expect("the restarted review");
}

// ---------------------------------------------------------------------------
// Reviews in progress: the title bar's review picker lists every review this
// device holds work for, and choosing one replaces the window's review at the
// revisions it was pinned to.
// ---------------------------------------------------------------------------

const NOW: i64 = 1_800_000_000;

/// Hold the clock the window measures ages from at `seconds`.
fn set_clock(cx: &mut TestAppContext, seconds: i64) {
    cx.update(|cx| cx.set_global(proofread_clock::Clock::fixed(seconds)));
}

/// The identity of the review picker's row for `main..feature`, as the picker
/// itself names it. A review's row names the repository it was read in as well
/// as its branches, so a test reads the identity off the screen.
fn in_progress_row(window: &gpui_kit::Window, feature: &str) -> String {
    support::review_row(window, &format!("{feature} into main · "))
        .unwrap_or_else(|| panic!("the review picker lists {feature} into main"))
}

/// The identity of the review picker's row that says `words` of itself, when
/// the picker lists it once: the rows of the same branch names read in two
/// repositories are told apart by what each holds.
fn row_saying(window: &gpui_kit::Window, words: &str) -> String {
    let mut found = support::review_rows(window)
        .into_iter()
        .filter(|(_, label)| label.contains(words));
    let row = found
        .next()
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("a review row saying {words:?}"));
    assert!(found.next().is_none(), "one review row says {words:?}");
    row
}

/// Open the title bar's review picker, where the reviews in progress are listed.
fn open_review_picker(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
    })
    .expect("open the review picker");
}

/// Review `main..feature` in a window that is already on the repository, and
/// mark its first file reviewed, at `seconds` on the held clock.
fn review_and_mark(cx: &mut TestAppContext, handle: AnyWindowHandle, feature: &str, seconds: i64) {
    set_clock(cx, seconds);
    compare(cx, handle, "main", feature);
    press(cx, handle, "r");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_review_picker_lists_the_reviews_in_progress_with_where_each_stands_most_recent_first(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    review_and_mark(cx, handle, "extra", NOW - 600);
    set_clock(cx, NOW);
    open_review_picker(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let topic = window
            .try_find(in_progress_row(window, "topic"))
            .expect("the first review is listed");
        let extra = window
            .try_find(in_progress_row(window, "extra"))
            .expect("the second review is listed");
        assert_eq!(topic.label(), Some("topic into main · Seen · 1 hour ago"));
        assert_eq!(
            extra.label(),
            Some("extra into main · Seen · 10 minutes ago")
        );
        assert!(
            extra.bounds().origin.y < topic.bounds().origin.y,
            "the review touched last is listed first"
        );
    })
    .expect("the reviews in progress");
}

/// The review picker chooses between identical branch names in two
/// repositories by the whole review: the source half of its identity decides
/// which review a row opens, so the `main..topic` of one repository never stands
/// in for the `main..topic` of another, however the list is ordered.
#[gpui_kit::test]
fn the_review_picker_chooses_between_the_same_branch_names_in_two_repositories(
    cx: &mut TestAppContext,
) {
    let first = reading();
    let second = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);

    // The same branch names read in two repositories, each with findings of its
    // own; the second was touched last, so it is listed first.
    set_clock(cx, NOW - 3_600);
    open_reading_repository(cx, handle, first.path());
    compare(cx, handle, "main", "topic");
    write_with_keys(cx, handle, "whole change", "The first repository's finding");
    set_clock(cx, NOW - 600);
    open_reading_repository(cx, handle, second.path());
    compare(cx, handle, "main", "topic");
    write_with_keys(
        cx,
        handle,
        "whole change",
        "The second repository's first finding",
    );
    write_with_keys(
        cx,
        handle,
        "whole change",
        "The second repository's second finding",
    );
    set_clock(cx, NOW);
    cx.run_until_parked();

    // Two rows, named the same way but for what each holds, and each its own
    // row: the one with two findings is listed first, being the one touched
    // last.
    open_review_picker(cx, handle);
    let (two, one, top) = cx
        .update_window(handle, |_, window, _| {
            let rows = support::review_rows(window);
            assert_eq!(rows.len(), 2, "one row per review: {rows:?}");
            let two = row_saying(window, "2 findings");
            let one = row_saying(window, "1 finding");
            assert_ne!(
                one, two,
                "the same branch names in two repositories are two rows"
            );
            (two, one, rows[0].0.clone())
        })
        .expect("the review picker");
    assert_eq!(two, top, "the review touched last is listed first");

    // Choosing the second repository's row opens its review, and not the same
    // branch names of the first.
    cx.update_window(handle, |_, window, cx| window.click(two.clone(), cx))
        .expect("choose the review of the second repository");
    cx.run_until_parked();
    open_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees_part(window, "The second repository's first finding")
                && sees_part(window, "The second repository's second finding"),
            "the review of the second repository is open"
        );
        assert!(
            !sees_part(window, "The first repository's finding"),
            "the first repository's findings are not"
        );
        assert_eq!(
            label_of(window, "proofread-titlebar-repository").as_deref(),
            Some(second.fixture.display_name().as_str()),
            "its repository is the one on screen"
        );
    })
    .expect("the second repository's review");

    // Choosing the other row puts that review first in the list, and the rows
    // keep their identities: the one with two findings is the same row, and
    // still opens the second repository's review.
    set_clock(cx, NOW + 60);
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| window.click(one.clone(), cx))
        .expect("choose the review of the first repository");
    cx.run_until_parked();
    open_draft(cx, handle);
    settle_until(cx, handle, |window| {
        sees_part(window, "The first repository's finding")
    });
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = support::review_rows(window);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].0, one, "the review chosen last is listed first");
        assert_eq!(
            row_saying(window, "2 findings"),
            two,
            "the second repository's row is the same row, wherever it is listed"
        );
    })
    .expect("the reordered review picker");
    cx.update_window(handle, |_, window, cx| window.click(two.clone(), cx))
        .expect("choose the second repository's review again");
    cx.run_until_parked();
    open_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees_part(window, "The second repository's second finding"),
            "the row still opens the review it names"
        );
        assert!(
            !sees_part(window, "The first repository's finding"),
            "and not the review that was chosen in between"
        );
    })
    .expect("the second repository's review again");
}

#[gpui_kit::test]
fn choosing_a_review_in_progress_replaces_the_window_s_review_at_its_pinned_revisions(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    // The feature moves on after the review was read.
    let moved = reading.commit_on(
        "topic",
        "Rewrite the library",
        &[("src/lib.rs", "fn rewritten() {}\n")],
    );

    // Another review, with things open and said in it that belong to it alone.
    review_and_mark(cx, handle, "extra", NOW - 600);
    cx.update_window(handle, |_, window, _| {
        assert!(list_has(window, "Modified: notes.md, reviewed"));
    })
    .expect("the second review is open");
    open_draft(cx, handle);
    press(cx, handle, "s");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-findings-tab").is_some());
        assert!(
            window.try_find("proofread-finish").is_some(),
            "Finish review opens on a branch review, on its handoff side"
        );
    })
    .expect("the second review has the Findings tab and Finish review open");

    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("choose the first review");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label == format!("Feature topic · {}", short(&reading.topic_tip)))
            && label_of(window, "proofread-files-coverage").is_some()
    });

    cx.update_window(handle, |_, window, _| {
        assert_ne!(short(&moved), short(&reading.topic_tip));
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you"),
            "the first review's own marks"
        );
        assert!(list_has(window, "Added: src/extra.rs, reviewed"));
        assert!(
            !list_has(window, "Modified: notes.md, reviewed")
                && !list_has(window, "Modified: notes.md"),
            "nothing of the other review is listed"
        );
        assert!(
            window.try_find("proofread-findings-tab").is_none(),
            "the tab that was open in the other review is closed: this one opens on its own"
        );
        assert!(
            window.try_find("proofread-finish").is_none(),
            "the panel the other review had open is closed"
        );
    })
    .expect("the first review replaced the second");
    // It was read at the pinned revisions, and still says the feature moved.
    let expected = format!(
        "The feature branch moved: {} → {} (1 new commit)",
        short(&reading.topic_tip),
        short(&moved)
    );
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-notice").as_deref() == Some(expected.as_str())
    });
}

/// Whether the changed-file list has a visible row named exactly `label`.
fn list_has(window: &gpui_kit::Window, label: &str) -> bool {
    // With another tab showing the list has no rows at all, and a `!list_has`
    // would pass on nothing.
    assert!(
        window.try_find("proofread-findings-tab").is_none()
            && window.try_find("proofread-files-coverage").is_some(),
        "the Files tab must be showing to read its rows"
    );
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .any(|row| row.visible() && row.label() == Some(label))
}

#[gpui_kit::test]
fn a_restart_reopens_the_review_that_was_chosen_and_still_lists_the_others(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    review_and_mark(cx, handle, "extra", NOW - 600);
    set_clock(cx, NOW);
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("choose the first review");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-files-coverage").is_some()
            && label_of(window, "proofread-branch-feature")
                .is_some_and(|label| label.starts_with("Feature topic"))
    });
    cx.run_until_parked();

    // No close path: the next run starts from what reached the disk.
    let (mut restarted, handle) = restart(cx, &root);
    set_clock(&mut restarted, NOW);
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-files-coverage").is_some()
            && label_of(window, "proofread-branch-feature")
                .is_some_and(|label| label.starts_with("Feature topic"))
    });
    // The review picker still lists both, the one on screen marked.
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-review-switch", cx);
            window.render_frame(cx);
            let topic = window.try_find(in_progress_row(window, "topic"));
            let extra = window.try_find(in_progress_row(window, "extra"));
            let (Some(topic), Some(extra)) = (topic, extra) else {
                panic!("both reviews are listed after the restart");
            };
            assert_eq!(topic.checked(), Some(true), "the review on screen");
            assert_eq!(extra.checked(), Some(false));
            assert!(
                topic.bounds().origin.y < extra.bounds().origin.y,
                "the review chosen last is the most recent"
            );
            assert_eq!(
                extra.label(),
                Some("extra into main · Seen · 10 minutes ago")
            );
        })
        .expect("the restarted window");
}

const TITLE_BAR_REVIEW: &str = "proofread-titlebar-review";

#[gpui_kit::test]
fn the_title_bar_names_the_open_review_in_every_view_and_returns_to_it(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW);
    let review_picker_bounds = cx
        .update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, TITLE_BAR_REVIEW).as_deref(),
                Some("Review topic into main"),
                "the review, and no count of marked files, in the review view"
            );
            assert!(
                window.try_find("proofread-sidebar").is_none(),
                "opening a review collapses the sidebar"
            );
            window.find("proofread-review-switch").bounds()
        })
        .expect("the review view");

    // Back on the repository: the sidebar is shown again and the title bar
    // still names the review.
    support::run_command_via(cx, handle, "back to the repository");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_none()
            && window.try_find("proofread-sidebar").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, TITLE_BAR_REVIEW).as_deref(),
            Some("Review topic into main"),
            "the review is named in the repository view too"
        );
        assert_eq!(
            window.find("proofread-review-switch").bounds(),
            review_picker_bounds,
            "switching places does not move the picker"
        );
    })
    .expect("the repository view");

    // Choosing it returns to that review, read at the revisions it was pinned to.
    cx.update_window(handle, |_, window, cx| window.click(TITLE_BAR_REVIEW, cx))
        .expect("choose the review in the title bar");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label == format!("Feature topic · {}", short(&reading.topic_tip)))
            && label_of(window, "proofread-files-coverage").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-sidebar").is_none());
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you")
        );
    })
    .expect("back in the review");
}

#[gpui_kit::test]
fn the_title_bar_switcher_lists_the_reviews_in_progress_and_choosing_one_replaces_the_review(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    review_and_mark(cx, handle, "extra", NOW - 600);
    set_clock(cx, NOW);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        let topic = window
            .try_find(in_progress_row(window, "topic"))
            .expect("the first review is offered");
        let extra = window
            .try_find(in_progress_row(window, "extra"))
            .expect("the second review is offered");
        assert_eq!(topic.label(), Some("topic into main · Seen · 1 hour ago"));
        assert!(
            extra.bounds().origin.y < topic.bounds().origin.y,
            "most recent first"
        );
        assert_eq!(
            extra.checked(),
            Some(true),
            "the review on screen is marked"
        );
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("open the switcher");
    settle_until(cx, handle, |window| {
        label_of(window, TITLE_BAR_REVIEW).as_deref() == Some("Review topic into main")
            && label_of(window, "proofread-files-coverage").is_some()
            && label_of(window, "proofread-branch-feature")
                .is_some_and(|label| label.starts_with("Feature topic"))
    });
}

#[gpui_kit::test]
fn the_palette_lists_switching_review_and_going_back_to_the_repository(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::command_label(window, cx, "switch review", "switch-review").as_deref(),
            Some("Switch review…"),
            "with a repository open there are branches to review before any review exists"
        );
        let back = support::command_label(window, cx, "back to", "back-to-repository");
        assert!(
            back.is_some_and(|label| label.contains("Unavailable")),
            "going back says why it cannot run before there is a review"
        );
    })
    .expect("no review yet");
    review_and_mark(cx, handle, "topic", NOW);
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::command_label(window, cx, "switch review", "switch-review").as_deref(),
            Some("Switch review…")
        );
        assert_eq!(
            support::command_label(window, cx, "back to the repository", "back-to-repository")
                .as_deref(),
            Some("Back to the repository")
        );
    })
    .expect("a review in progress");
}

#[gpui_kit::test]
fn a_commit_on_a_branch_with_a_review_in_progress_offers_to_continue_that_review(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW);
    support::run_command_via(cx, handle, "back to the repository");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/main")
            .is_some()
            && label_of(window, "proofread-commit-subject").is_some()
    });

    // A commit that is not on the reviewed branch, or is on one with no review
    // in progress, offers nothing.
    for subject in ["Open the workspace", "Propose something else"] {
        select_commit(cx, handle, subject);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-continue-review").is_none(),
                "{subject} is on no branch with a review in progress"
            );
        })
        .expect("no continuation");
    }

    // The branch's own commit leads back into its review: on its tip the
    // Review menu's default is that review, so the header has no second
    // button for it; the palette's command and Enter, Enter still do.
    select_commit(cx, handle, "Propose changes");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-continue-review").is_none()
    });
    support::run_command_via(cx, handle, "continue the review of this commit");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label == format!("Feature topic · {}", short(&reading.topic_tip)))
            && label_of(window, "proofread-files-coverage").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 2 reviewed · 1 by you"),
            "the review is the one that was in progress"
        );
    })
    .expect("the review continues");
}

/// When the branch has moved on since the review, the Review menu's default is
/// *New since your last review*, not the review itself: the header keeps its
/// button back to that review.
#[gpui_kit::test]
fn a_commit_whose_menu_leads_with_new_since_still_offers_to_continue_the_review(
    cx: &mut TestAppContext,
) {
    let mut reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW);
    support::run_command_via(cx, handle, "back to the repository");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/main")
            .is_some()
    });
    // The branch gains a commit, as an agent pushing again does, and the
    // window is opened anew on it.
    reading.topic_tip = reading.commit_on("topic", "Propose more", &[("more.md", "more\n")]);
    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    let cx = &mut restarted;
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/main")
            .is_some()
            && label_of(window, "proofread-commit-subject").is_some()
    });
    select_commit(cx, handle, "Propose changes");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-continue-review").is_some()
    });
}

/// Select the commit whose row names `subject`, as a reviewer clicks it.
fn select_commit(cx: &mut TestAppContext, handle: AnyWindowHandle, subject: &str) {
    cx.update_window(handle, |_, window, cx| {
        let row = window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .find(|row| row.visible() && row.label().is_some_and(|label| label.contains(subject)))
            .unwrap_or_else(|| panic!("a commit row for {subject}"));
        let center = row.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
    })
    .expect("select the commit");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-commit-subject").as_deref() == Some(subject)
    });
}

#[gpui_kit::test]
fn a_review_that_cannot_be_reopened_is_listed_with_the_reason_and_a_retry_and_its_findings_stay_readable(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    set_clock(cx, NOW - 3_600);
    compare(cx, handle, "main", "topic");
    write_with_keys(cx, handle, "whole change", "Words about the topic review");
    review_and_mark(cx, handle, "extra", NOW - 600);
    set_clock(cx, NOW);

    // The topic branch is deleted, and its pinned tip is gone from the object
    // database as after a force-push and a garbage collection.
    reading
        .fixture
        .repository
        .find_reference("refs/heads/topic")
        .expect("the topic branch")
        .delete()
        .expect("delete the branch");
    let id = reading.topic_tip.to_string();
    let object = reading
        .path()
        .join(".git/objects")
        .join(&id[..2])
        .join(&id[2..]);
    let aside = root.dir.path().join("topic-tip.object");
    std::fs::rename(&object, &aside).expect("remove the loose commit");

    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("choose the review whose branch is gone");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-resume-problem").is_some()
    });
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = window
            .try_find(in_progress_row(window, "topic"))
            .expect("the review that cannot be reopened is still listed");
        let label = row.label().unwrap_or_default();
        assert!(
            label.starts_with("topic into main · could not be reopened: "),
            "{label}"
        );
        assert!(
            label.contains(&format!(
                "({}) could not be read",
                short(&reading.topic_tip)
            )),
            "the reason names the revision that cannot be read: {label}"
        );
        assert!(
            sees_part(window, "Words about the topic review"),
            "its findings stay readable without the diff"
        );
    })
    .expect("the failure is listed");

    // The review cannot be shown, so it has no comparison of its own: asking
    // for a finding while it is unavailable opens no editor against whatever
    // comparison the source offers, and nothing reaches the review's draft.
    press(cx, handle, "escape");
    let kept = drafts_text(&root);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-commands", cx);
        window.render_frame(cx);
        window.input("Write a finding on the whole change", cx);
        window.render_frame(cx);
        window.click("proofread-command/write-comparison-finding", cx);
    })
    .expect("ask to write a finding");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_none(),
            "no editor opens without the review's own comparison"
        );
    })
    .expect("no editor without the comparison");
    assert_eq!(
        drafts_text(&root),
        kept,
        "nothing was written against the comparison the review does not own"
    );

    // The revision is back: choosing it again from the picker opens the review.
    std::fs::rename(&aside, &object).expect("restore the commit");
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "topic into main · ")
    })
    .expect("try again");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-resume-problem").is_none()
            && label_of(window, "proofread-branch-feature").is_some_and(|label| {
                label == format!("Feature topic · {}", short(&reading.topic_tip))
            })
    });
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let label = window
            .try_find(in_progress_row(window, "topic"))
            .and_then(|row| row.label().map(str::to_owned))
            .unwrap_or_default();
        assert!(!label.contains("could not be reopened"), "{label}");
    })
    .expect("the review is back");
}

/// A review picker row and a commit row are navigations: words that cannot be
/// kept stop both, and neither destination is recorded until they can.
#[gpui_kit::test]
fn a_dirty_editor_stops_the_navigation_to_a_saved_review_or_a_commit(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    review_and_mark(cx, handle, "extra", NOW - 600);
    set_clock(cx, NOW);
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "topic into main · ")
    })
    .expect("back in the first review");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-file-indicator").is_some()
    });
    press(cx, handle, "c");
    write_words(cx, handle, "Half a thought");
    let aside = obstruct_drafts(&root);
    let before = saved_state(&root);

    // The other saved review cannot be opened: the words would be lost.
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "extra into main · ")
    })
    .expect("choose the other review");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-branch-feature").as_deref(),
            Some(format!("Feature topic · {}", short(&reading.topic_tip)).as_str()),
            "the review on screen stayed"
        );
        assert_eq!(
            composer_words(window).as_deref(),
            Some("Half a thought"),
            "the editor holds the exact text that was typed"
        );
        assert!(
            label_of(window, "proofread-composer-problem")
                .is_some_and(|words| words.contains("Could not finish saving")),
            "the editor says why: {:?}",
            label_of(window, "proofread-composer-problem")
        );
    })
    .expect("the review, its words and the reason");
    assert_eq!(
        saved_state(&root),
        before,
        "an aborted navigation recorded no destination"
    );

    // Nor does a commit of the feature, which would leave the review behind.
    let commit = format!("proofread-branch-commit/{}", reading.topic_tip);
    cx.update_window(handle, |_, window, cx| {
        support::show_commits(window, cx);
        window.render_frame(cx);
    })
    .expect("open the commits");
    cx.run_until_parked();
    let before_commit = saved_state(&root);
    cx.update_window(handle, |_, window, cx| window.click(commit.clone(), cx))
        .expect("open the feature's commit");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-branch-title").is_some(),
            "the review is still on screen"
        );
        assert_eq!(
            composer_words(window).as_deref(),
            Some("Half a thought"),
            "the words are still in the editor"
        );
    })
    .expect("the review kept");
    assert_eq!(
        saved_state(&root),
        before_commit,
        "the refused commit did not become the recorded destination"
    );

    // The disk recovers: the same commit, without typing again, carries the
    // words to the draft and leaves.
    restore_drafts(&root, aside);
    cx.update_window(handle, |_, window, cx| window.click(commit.clone(), cx))
        .expect("choose the commit again");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_none()
            && label_of(window, "proofread-commit-subject").as_deref() == Some("Propose changes")
    });
    assert!(
        drafts_text(&root).contains("Half a thought"),
        "the retried navigation carried the words: {}",
        drafts_text(&root)
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_none(),
            "the editor did not survive the review it belonged to"
        );
    })
    .expect("no stale editor on the commit");

    // The review that was left does not outlive it: choosing the other saved
    // review opens it as any saved row does, with nothing of the last visit
    // (an editor holding its words) to refuse the switch.
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "extra into main · ")
    })
    .expect("choose the other saved review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-branch-feature")
                .as_deref()
                .is_some_and(|label| label.starts_with("Feature extra · "))
    });
}

/// Comparing another two branches is a visit too: words that cannot be kept
/// stop it, and the comparison that opens next has none of them.
#[gpui_kit::test]
fn a_dirty_editor_stops_a_new_branch_comparison_and_keeps_its_words(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    press(cx, handle, "c");
    write_words(cx, handle, "Half a thought");
    let aside = obstruct_drafts(&root);
    let before = saved_state(&root);

    // Another comparison cannot be started: its pins and its draft would take
    // the place of the review the words belong to.
    start_comparison(cx, handle, "main", "extra");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-branch-feature").as_deref(),
            Some(format!("Feature topic · {}", short(&reading.topic_tip)).as_str()),
            "the review on screen stayed"
        );
        assert_eq!(composer_words(window).as_deref(), Some("Half a thought"));
        assert!(
            label_of(window, "proofread-composer-problem")
                .is_some_and(|words| words.contains("Could not finish saving")),
            "the editor says why: {:?}",
            label_of(window, "proofread-composer-problem")
        );
    })
    .expect("the review, its words and the reason");
    assert_eq!(
        saved_state(&root),
        before,
        "an aborted comparison recorded no destination"
    );

    // The disk recovers: the same comparison, without typing again, carries the
    // words to the review they belong to and opens its own draft empty.
    restore_drafts(&root, aside);
    start_comparison(cx, handle, "main", "extra");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-branch-feature")
                .as_deref()
                .is_some_and(|label| label.starts_with("Feature extra · "))
            && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_none(),
            "the editor did not survive the review it belonged to"
        );
    })
    .expect("no stale editor in the comparison that opened");
    assert_eq!(
        drafts_text(&root).matches("Half a thought").count(),
        1,
        "the words are with the review they were typed in, and not with the new one: {}",
        drafts_text(&root)
    );
}

/// A source command is a visit too: words that cannot be kept stop it, and the
/// sample opens with none of the last review's editor or draft.
#[gpui_kit::test]
fn a_dirty_editor_stops_the_sample_source_and_retries(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    press(cx, handle, "c");
    write_words(cx, handle, "Half a thought");
    let aside = obstruct_drafts(&root);
    let before = saved_state(&root);

    // The sample is another source: its own draft would take the place of the
    // review the words belong to.
    support::run_command_via(cx, handle, "Open sample review");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-branch-title").is_some(),
            "the review on screen stayed"
        );
        assert_eq!(composer_words(window).as_deref(), Some("Half a thought"));
        assert!(
            label_of(window, "proofread-composer-problem")
                .is_some_and(|words| words.contains("Could not finish saving")),
            "the editor says why: {:?}",
            label_of(window, "proofread-composer-problem")
        );
    })
    .expect("the review, its words and the reason");
    assert_eq!(
        saved_state(&root),
        before,
        "an aborted source change recorded no destination"
    );

    // The disk recovers: the same command, without typing again, carries the
    // words to the review they belong to and opens the sample empty.
    restore_drafts(&root, aside);
    support::run_command_via(cx, handle, "Open sample review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-sample-notice").is_some()
            && window.try_find("proofread-branch-title").is_none()
    });
    assert_eq!(
        drafts_text(&root).matches("Half a thought").count(),
        1,
        "the words are with the review they were typed in, and not with the sample: {}",
        drafts_text(&root)
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-composer").is_none(),
            "the editor did not survive the review it belonged to"
        );
    })
    .expect("no stale editor in the sample");
}

/// Another two branches are another review: the comparison that opens keeps
/// nothing of the last visit's own state, including the view its last list had.
#[gpui_kit::test]
fn another_comparison_starts_with_nothing_of_the_last_visit(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    // The Commits view belongs to the review on screen, not to the window.
    cx.update_window(handle, |_, window, cx| {
        support::show_commits(window, cx);
    })
    .expect("open the commits");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-branch-commits").is_some(),
            "the commits view is open"
        );
    })
    .expect("the commits view");

    start_comparison(cx, handle, "main", "extra");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-branch-feature")
                .as_deref()
                .is_some_and(|label| label.starts_with("Feature extra · "))
            && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-branch-commits").is_none(),
            "the comparison opened at the files, not where the last review was"
        );
    })
    .expect("the new comparison has its own views");
}

/// A review left behind is not the workspace's review, even when the sidebar
/// was already the reviewer's: Ctrl+B is a choice inside the review, not a
/// departure, so it must not be what makes the state file keep it.
#[gpui_kit::test]
fn leaving_a_review_with_the_sidebar_shown_records_that_nothing_is_open(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    assert!(
        records_a_review(&root),
        "the review being read is what the workspace records"
    );
    // The sidebar is shown again while the review stays on screen.
    press(cx, handle, "ctrl-b");

    // Another source is another visit: the sample opens, and the review is no
    // longer what the workspace records.
    support::run_command_via(cx, handle, "Open sample review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-sample-notice").is_some()
            && window.try_find("proofread-branch-title").is_none()
    });
    assert!(
        !records_a_review(&root),
        "the sample is what is open, not the review that was left"
    );
}

/// Nor does leaving for one of the review's own commits: the history is the
/// workspace's, and the review is not what an restart reopens.
#[gpui_kit::test]
fn leaving_a_review_for_a_commit_with_the_sidebar_shown_records_nothing_open(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    press(cx, handle, "ctrl-b");
    cx.update_window(handle, |_, window, cx| {
        support::show_commits(window, cx);
        window.render_frame(cx);
    })
    .expect("open the commits");
    cx.run_until_parked();
    let commit = format!("proofread-branch-commit/{}", reading.topic_tip);
    cx.update_window(handle, |_, window, cx| window.click(commit.clone(), cx))
        .expect("open the review's commit");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_none()
            && label_of(window, "proofread-commit-subject").as_deref() == Some("Propose changes")
    });
    assert!(
        !records_a_review(&root),
        "the commit is what is shown, and no review is what the workspace records"
    );
}

/// A save from a picker that cannot happen returns the reviewer to the editor
/// itself: the picker that asked for the destination must not stay over the
/// words, holding the keyboard away from them.
#[gpui_kit::test]
fn a_refused_save_from_a_picker_returns_the_keyboard_to_the_editor(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    press(cx, handle, "c");
    write_words(cx, handle, "Half a thought");
    let aside = obstruct_drafts(&root);
    let before = saved_state(&root);

    // A pull request asked for by its address is a navigation: the address is
    // not sent when the words cannot be kept, and the editor is put back in
    // front of the reviewer.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-p", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input("https://example.test/pull/1", cx);
        window.press("enter", cx);
    })
    .expect("ask for the pull request");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-picker").is_none(),
            "the address picker does not stay over the editor"
        );
        assert_eq!(composer_words(window).as_deref(), Some("Half a thought"));
        assert!(
            composer_has_keyboard(window),
            "the keyboard is in the words that could not be kept"
        );
        assert!(
            label_of(window, "proofread-composer-problem")
                .is_some_and(|words| words.contains("Could not finish saving")),
            "the editor says why: {:?}",
            label_of(window, "proofread-composer-problem")
        );
    })
    .expect("the editor and its reason");
    assert_eq!(saved_state(&root), before, "nothing was recorded on disk");

    // The same for a repository named in the repository picker.
    let path = reading.path().to_string_lossy().into_owned();
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(path.as_str(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("ask for the repository");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-picker").is_none(),
            "the repository picker does not stay over the editor"
        );
        assert_eq!(composer_words(window).as_deref(), Some("Half a thought"));
        assert!(
            composer_has_keyboard(window),
            "the keyboard is back in the words"
        );
    })
    .expect("the editor after the repository was refused");
    assert_eq!(saved_state(&root), before, "nothing was recorded on disk");

    // The disk recovers: the same repository, without typing again, carries the
    // words to the review they were typed in and opens it.
    restore_drafts(&root, aside);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(path.as_str(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository again");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_none()
    });
    assert_eq!(
        drafts_text(&root).matches("Half a thought").count(),
        1,
        "the words are with the review they were typed in: {}",
        drafts_text(&root)
    );
}

/// Compare branches is a command without a button: both choices are typed and
/// confirmed, and the comparison it opens takes the keyboard so the review can
/// be read the way any other is.
#[gpui_kit::test]
fn compare_branches_can_be_chosen_and_read_by_keyboard(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    // The words are in an editor when the command is pressed: they reach the
    // review they belong to, and the keyboard does not stay where they were.
    press(cx, handle, "c");
    write_words(cx, handle, "Half a thought");
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-d", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input("main", cx);
        window.press("enter", cx);
    })
    .expect("choose the target by keyboard");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input("extra", cx);
        window.press("enter", cx);
    })
    .expect("choose the feature by keyboard");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-picker").is_none()
            && window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-branch-feature")
                .as_deref()
                .is_some_and(|label| label.starts_with("Feature extra · "))
            && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_none(),
            "the editor did not follow the review it belonged to"
        );
    })
    .expect("no stale editor");
    assert_eq!(
        drafts_text(&root).matches("Half a thought").count(),
        1,
        "the words are with the review they were typed in: {}",
        drafts_text(&root)
    );
    // The comparison that opened has the keyboard: the first file is marked
    // the way it is marked from any other review.
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert!(
            sees(window, "Modified: notes.md, reviewed"),
            "the keyboard is in the comparison that just opened"
        );
    })
    .expect("the comparison takes the keyboard");
}

/// Choose `target` and `feature` in the two pickers, without waiting for the
/// comparison: a caller asserts what a refused start left on screen.
fn start_comparison(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    settle_until(cx, handle, |window| {
        window
            .try_find(format!("proofread-branch-target/refs/heads/{target}"))
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-branch-target/refs/heads/{target}"), cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    settle_until(cx, handle, |window| {
        window
            .try_find(format!("proofread-branch-feature/refs/heads/{feature}"))
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-branch-feature/refs/heads/{feature}"), cx);
        window.render_frame(cx);
    })
    .expect("choose the feature");
}

#[gpui_kit::test]
fn a_pull_request_review_that_cannot_be_reached_is_listed_with_the_reason_and_a_retry(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let github = GitHub::serving([pull_request()]);
    let address = github.url().trim_start_matches("http://").to_owned();
    let root = Root::new();
    let handle = open_app_with(cx, &root, root.github_sources(&github.url()));
    open_reading_repository(cx, handle, reading.path());

    // A branch review with a mark, then a pull request with a finding and a mark.
    set_clock(cx, NOW - 3_600);
    compare(cx, handle, "main", "topic");
    press(cx, handle, "r");
    set_clock(cx, NOW - 600);
    open_pull_request(cx, handle);
    write_with_keys(cx, handle, "whole change", "Words about the pull request");
    press(cx, handle, "r");
    set_clock(cx, NOW);

    // Leave the pull request for the branch review, and GitHub goes away.
    // Choosing the pull request then says why it is not shown.
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("choose the branch review");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-branch-feature").is_some()
            && label_of(window, "proofread-files-coverage").is_some()
    });
    drop(github);
    let row = pull_request_row_id(cx, handle);
    cx.update_window(handle, |_, window, cx| window.click(row.clone(), cx))
        .expect("choose the pull request");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-resume-problem")
            .is_some_and(|alert| alert.contains("Couldn't reach GitHub"))
    });
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let label = window
            .try_find(row.clone())
            .and_then(|row| row.label().map(str::to_owned))
            .unwrap_or_default();
        assert!(
            label.starts_with("#12 Add the pull request reader · could not be reopened: "),
            "{label}"
        );
        assert!(label.contains("Couldn't reach GitHub"), "{label}");
        assert!(
            sees_part(window, "Words about the pull request"),
            "its findings stay readable without the diff"
        );
    })
    .expect("the failure is listed");

    // GitHub is back at the same address: choosing it again opens the review.
    let back = GitHub::serving_at(&address, [pull_request()]);
    cx.update_window(handle, |_, window, cx| window.click(row.clone(), cx))
        .expect("try again");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-resume-problem").is_none()
            && label_of(window, "proofread-review-title").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 1 reviewed · 1 by you"),
            "the pull request's own marks"
        );
    })
    .expect("the pull request is back");
    assert!(
        back.received()
            .iter()
            .all(|request| request.method == "GET")
    );
}

/// The review picker's row of the pull request, with the picker left open.
fn pull_request_row_id(cx: &mut TestAppContext, handle: AnyWindowHandle) -> String {
    open_review_picker(cx, handle);
    cx.update_window(handle, |_, window, _| {
        window
            .find_all_by_role(Role::Button)
            .into_iter()
            .filter(|row| {
                row.path()
                    .last()
                    .is_some_and(|id| format!("{id}").starts_with("proofread-review-choice/"))
            })
            .find(|row| row.label().is_some_and(|label| label.starts_with("#12 ")))
            .map(|row| {
                row.path()
                    .last()
                    .map(|id| format!("{id}"))
                    .unwrap_or_default()
            })
            .expect("the pull request is listed")
    })
    .expect("the review picker")
}

#[gpui_kit::test]
fn a_pull_request_is_left_for_the_repository_and_returned_to_from_the_title_bar(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let github = GitHub::serving([pull_request()]);
    let root = Root::new();
    let handle = open_app_with(cx, &root, root.github_sources(&github.url()));
    open_reading_repository(cx, handle, reading.path());
    set_clock(cx, NOW);
    open_pull_request(cx, handle);
    press(cx, handle, "r");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, TITLE_BAR_REVIEW).as_deref(),
            Some("Review #12"),
            "the pull request is named by its number"
        );
        assert!(window.try_find("proofread-sidebar").is_none());
    })
    .expect("the pull request is open");

    support::run_command_via(cx, handle, "back to the repository");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-header").is_none()
            && window.try_find("proofread-sidebar").is_some()
            && label_of(window, "proofread-commit-subject").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            label_of(window, TITLE_BAR_REVIEW).as_deref(),
            Some("Review #12"),
            "the title bar still names it"
        );
        window.click(TITLE_BAR_REVIEW, cx);
    })
    .expect("choose it in the title bar");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-review-title").as_deref() == Some("Add the pull request reader")
            && label_of(window, "proofread-files-coverage").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-sidebar").is_none());
    })
    .expect("back in the pull request");
}

/// Whether the list column's tab with this name is the open one.
fn open_tab(window: &gpui_kit::Window, name: &str) -> bool {
    window.find_all_by_role(Role::Tab).iter().any(|tab| {
        tab.label().is_some_and(|label| label.starts_with(name)) && tab.selected() == Some(true)
    })
}

#[gpui_kit::test]
fn the_open_tab_of_the_list_column_is_restored_after_a_restart(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW);
    cx.update_window(handle, |_, window, _| {
        assert!(open_tab(window, "Files"), "a review opens on its files");
    })
    .expect("the first tab");
    support::open_list_tab_in(cx, handle, 1);
    cx.update_window(handle, |_, window, _| {
        assert!(open_tab(window, "Findings"));
    })
    .expect("the Findings tab");

    // No close path: the next run starts from what reached the disk.
    let (mut restarted, handle) = restart(cx, &root);
    set_clock(&mut restarted, NOW);
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label.starts_with("Feature topic"))
            && open_tab(window, "Findings")
    });
}

#[gpui_kit::test]
fn each_review_keeps_its_own_open_tab_across_a_switch(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    support::open_list_tab_in(cx, handle, 1);
    review_and_mark(cx, handle, "extra", NOW - 600);
    support::open_list_tab_in(cx, handle, 2);
    set_clock(cx, NOW);
    cx.update_window(handle, |_, window, _| {
        assert!(open_tab(window, "Commits"));
    })
    .expect("the second review's tab");

    // Back to the first: its own tab, not the one that was just open.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("choose the first review");
    settle_until(cx, handle, |window| {
        label_of(window, TITLE_BAR_REVIEW).as_deref() == Some("Review topic into main")
            && open_tab(window, "Findings")
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        support::click_review_row(window, cx, "extra into main · ");
    })
    .expect("choose the second review");
    settle_until(cx, handle, |window| {
        label_of(window, TITLE_BAR_REVIEW).as_deref() == Some("Review extra into main")
            && open_tab(window, "Commits")
    });
}

#[gpui_kit::test]
fn the_plugin_runs_view_is_restored_as_the_open_tab_after_a_restart(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW);
    support::run_command_via(cx, handle, "plugin runs");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-plugin-runs-tab").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .find_all_by_role(Role::Tab)
                .iter()
                .all(|tab| tab.selected() != Some(true)),
            "no tab of the strip is selected while Plugin runs is open"
        );
    })
    .expect("the view");

    // No close path: the next run starts from what reached the disk.
    let (mut restarted, handle) = restart(cx, &root);
    set_clock(&mut restarted, NOW);
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label.starts_with("Feature topic"))
            && window.try_find("proofread-plugin-runs-tab").is_some()
    });
}

#[gpui_kit::test]
fn with_coverage_off_the_title_bar_and_the_reviews_in_progress_show_no_reviewed_count(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    review_and_mark(cx, handle, "extra", NOW - 600);

    // The reviewer turns coverage Off in the preferences and starts again.
    std::fs::write(
        root.dir.path().join("state/preferences.json"),
        "{\"version\": 1, \"coverage\": \"off\"}",
    )
    .expect("write the preferences document");
    let (mut restarted, handle) = restart(cx, &root);
    set_clock(&mut restarted, NOW);
    settle_until(&mut restarted, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label.starts_with("Feature "))
            && label_of(window, TITLE_BAR_REVIEW).is_some()
    });
    restarted
        .update_window(handle, |_, window, _| {
            let title = label_of(window, TITLE_BAR_REVIEW).unwrap();
            assert_eq!(
                title, "Review extra into main",
                "the open review is named with no count"
            );
        })
        .expect("the title bar");

    // The reviews in progress, in the review picker, say no count either.
    open_review_picker(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            for feature in ["topic", "extra"] {
                let row = window
                    .try_find(in_progress_row(window, feature))
                    .unwrap_or_else(|| panic!("{feature} is listed"));
                let label = row.label().unwrap_or_default();
                assert!(
                    label.starts_with(&format!("{feature} into main")) && !label.contains(" of "),
                    "no reviewed-of-total count with coverage Off: {label}"
                );
            }
        })
        .expect("the review picker");
}

// ---------------------------------------------------------------------------
// Reviews in progress include the reviews that have a draft or coverage in the
// store and no record: what an earlier build left behind.
// ---------------------------------------------------------------------------

/// Leave the state as the build before review records left it: the draft and
/// the coverage stay, and no record and no workspace file says what was open.
fn forget_the_records(root: &Root) {
    let state = root.dir.path().join("state");
    let _ = std::fs::remove_dir_all(state.join("reviews"));
    let _ = std::fs::remove_file(state.join("workspace.json"));
}

/// What the review picker says of `main..feature`, with the picker closed again.
fn listed_row(cx: &mut TestAppContext, handle: AnyWindowHandle, feature: &str) -> String {
    open_review_picker(cx, handle);
    cx.run_until_parked();
    let label = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(in_progress_row(window, feature))
                .expect("the review picker lists the review")
                .label()
                .unwrap_or_default()
                .to_owned()
        })
        .expect("the review picker");
    press(cx, handle, "escape");
    label
}

#[gpui_kit::test]
fn a_review_with_only_a_draft_from_before_records_is_listed_and_continues(cx: &mut TestAppContext) {
    let reading = reading();
    let root = Root::new();
    read_topic(cx, &root, &reading);
    forget_the_records(&root);
    assert!(
        !root.dir.path().join("state/reviews").exists(),
        "nothing but the draft says this review exists"
    );

    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-review-switch").is_some()
    });
    let label = listed_row(&mut restarted, handle, "topic");
    assert!(label.starts_with("topic into main · "), "{label}");
    assert!(
        !label.contains("could not be reopened") && !label.contains("reviewed"),
        "it can be opened, and no total is invented: {label}"
    );

    open_review_picker(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, cx| {
            support::click_review_row(window, cx, "topic into main · ");
        })
        .expect("choose the review");
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
    });
    open_draft(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert!(
                sees_part(window, "Check the second edit"),
                "the finding is in the review that was continued"
            );
        })
        .expect("the continued review");
    assert!(
        std::fs::read_dir(root.dir.path().join("state/reviews"))
            .expect("opening it wrote its record")
            .any(|entry| entry.is_ok()),
        "the record is written from now on"
    );
}

#[gpui_kit::test]
fn a_review_with_only_a_coverage_file_is_listed_with_why_it_cannot_be_continued(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    review_and_mark(cx, handle, "topic", NOW - 3_600);
    cx.run_until_parked();
    forget_the_records(&root);

    let (mut restarted, handle) = restart(cx, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-review-switch").is_some()
    });
    let label = listed_row(&mut restarted, handle, "topic");
    assert!(
        label.starts_with("topic into main · could not be reopened: "),
        "{label}"
    );
    open_review_picker(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, cx| {
            support::click_review_row(window, cx, "topic into main · ");
        })
        .expect("choose the review");
    restarted.run_until_parked();
    restarted
        .update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-branch-title").is_none(),
                "a review that cannot be reopened is not half-opened"
            );
        })
        .expect("not opened");
    let again = listed_row(&mut restarted, handle, "topic");
    assert!(
        again.contains("could not be reopened"),
        "still listed: {again}"
    );
}

#[gpui_kit::test]
fn the_review_picker_offers_the_other_branches_and_choosing_one_reviews_it_against_the_default_branch(
    cx: &mut TestAppContext,
) {
    let reading = reading();
    let root = Root::new();
    let handle = open_app(cx, &root);
    open_reading_repository(cx, handle, reading.path());
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-switch").is_some()
            && window
                .try_find("proofread-sidebar-ref/refs/heads/main")
                .is_some()
    });

    // Before any review exists, the chevron still lists the branches to review,
    // each with how far it is ahead of main, and the ways to start a review.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        let topic = window
            .try_find("proofread-branch-choice/refs/heads/topic")
            .expect("a branch with work of its own is offered");
        assert!(
            topic
                .label()
                .is_some_and(|label| label.starts_with("topic · 1 commit ahead of main")),
            "{:?}",
            topic.label()
        );
        assert!(
            window
                .try_find("proofread-branch-choice/refs/heads/main")
                .is_none(),
            "the default branch is what the others are reviewed against, not a choice"
        );
        assert!(
            window.try_find("proofread-review-start/branches").is_some(),
            "comparing any two branches is still one choice away"
        );
        window.click("proofread-branch-choice/refs/heads/topic", cx);
    })
    .expect("choose a branch in the review picker");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-branch-feature")
            .is_some_and(|label| label.starts_with("Feature topic"))
            && label_of(window, "proofread-branch-target")
                .is_some_and(|label| label.starts_with("Target main"))
    });

    // Once opened it is a review that was started, said in one word, and no
    // longer one of the other branches.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-branch-choice/refs/heads/topic")
                .is_none(),
            "a branch with a review is listed once"
        );
        let started = window
            .try_find(in_progress_row(window, "topic"))
            .expect("the review that was opened");
        assert!(
            started
                .label()
                .is_some_and(|label| label.starts_with("topic into main · Seen")),
            "{:?}",
            started.label()
        );
    })
    .expect("the review picker again");
}

/// A branch chosen under **Other branches** while a pull request is the review
/// on screen opens that branch's review.
///
/// The review picker is the one way to switch reviews, and it lists the
/// repository's other branches wherever the reviewer is: choosing one from a
/// pull request's review must show the branch comparison the row promises, not
/// close the picker on the pull request that was already there.
#[gpui_kit::test]
fn a_branch_chosen_while_reading_a_pull_request_opens_the_branch_review(cx: &mut TestAppContext) {
    /// The words in the open composer, which is where a failure leaves them.
    fn composer_text(window: &gpui_kit::Window) -> Option<String> {
        window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Finding text"))
            .and_then(|input| input.value().map(str::to_owned))
    }
    /// The list column's tabs that count threads.
    fn thread_tabs(window: &gpui_kit::Window) -> Vec<String> {
        window
            .find_all_by_role(Role::Tab)
            .into_iter()
            .filter_map(|tab| tab.label().map(str::to_owned))
            .filter(|label| label.starts_with("Threads"))
            .collect()
    }

    let reading = reading();
    let github = GitHub::serving([pull_request()]).with_discussion(
        "octo",
        "proofread",
        12,
        pull_request_discussion(),
    );
    let root = Root::new();
    let handle = open_app_with(cx, &root, root.github_sources(&github.url()));
    open_reading_repository(cx, handle, reading.path());
    open_pull_request(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-thread/github/1001").is_some()
    });

    // What belongs to the pull request: its thread, a reviewed file, a saved
    // finding and the place the reviewer was reading. Its row names the thread
    // it carries, so the row is read off the screen.
    let row = cx
        .update_window(handle, |_, window, _| {
            window
                .find_all_by_role(Role::ListItem)
                .into_iter()
                .filter_map(|row| row.label().map(str::to_owned))
                .find(|label| label.contains("Modified: src/lib.rs"))
                .expect("the pull request's file row")
        })
        .expect("the file row");
    open_file(cx, handle, &row);
    press(cx, handle, "r");
    press(cx, handle, "enter");
    press(cx, handle, "n");
    write_with_keys(
        cx,
        handle,
        "shift-c",
        "Check the pull request's second edit",
    );
    cx.update_window(handle, |_, window, _| {
        let named = label_of(window, TITLE_BAR_REVIEW).unwrap_or_default();
        assert!(
            named.contains("#12") && window.try_find("proofread-branch-title").is_none(),
            "the pull request is the review on screen: {named:?}"
        );
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 1 reviewed · 1 by you"),
            "the pull request's file is marked"
        );
        assert_eq!(thread_tabs(window), ["Threads · 1"], "and it has a thread");
        assert!(
            support::change_indicator(window)
                .is_some_and(|label| label.starts_with("Change 2 of 3")),
            "the reviewer is reading the second change"
        );
    })
    .expect("what the pull request holds");
    assert_eq!(drafts_of(&root).len(), 1, "one draft for the pull request");

    // New words are being typed when the disk refuses them: choosing the
    // branch must leave the pull request, its editor, its error and its focus
    // exactly as they are.
    cx.update_window(handle, |_, window, cx| support::finding_menu(window, cx, 2))
        .expect("open the composer on the whole change");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("A later thought", cx);
    })
    .expect("type");
    let draft = drafts_of(&root)
        .into_iter()
        .map(|(path, _)| path)
        .next()
        .expect("the pull request's draft");
    let backup = draft.with_file_name("previous-draft");
    std::fs::rename(&draft, &backup).unwrap();
    std::fs::create_dir(&draft).unwrap();

    open_review_picker(cx, handle);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-branch-choice/refs/heads/topic")
                .is_some(),
            "the repository's other branches are offered"
        );
        window.click("proofread-branch-choice/refs/heads/topic", cx);
    })
    .expect("choose another branch");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, TITLE_BAR_REVIEW).as_deref(),
            Some("Review #12"),
            "the pull request is still the review on screen"
        );
        assert!(
            window.try_find("proofread-branch-title").is_none(),
            "a branch that could not be left the review for is not started"
        );
        assert_eq!(
            composer_text(window).as_deref(),
            Some("A later thought"),
            "the words are still in the editor"
        );
        assert!(
            label_of(window, "proofread-composer-problem")
                .is_some_and(|words| words.contains("Could not finish saving")),
            "the editor says why"
        );
        assert!(
            window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .any(|input| input.focused() == Some(true)),
            "the keyboard stays in the words"
        );
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 1 reviewed · 1 by you"),
            "the pull request's mark is untouched"
        );
        assert!(
            support::change_indicator(window)
                .is_some_and(|label| label.starts_with("Change 2 of 3")),
            "and so is the place it was reading"
        );
    })
    .expect("the failed leave");

    // The disk is back. The same choice, without typing again, keeps the words
    // with the pull request's draft and opens the branch.
    std::fs::remove_dir(&draft).unwrap();
    std::fs::rename(&backup, &draft).unwrap();
    open_review_picker(cx, handle);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-branch-choice/refs/heads/topic", cx);
    })
    .expect("choose the branch again");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-branch-feature")
                .is_some_and(|label| label.starts_with("Feature topic"))
            && label_of(window, TITLE_BAR_REVIEW)
                .is_some_and(|label| label.contains("topic into main"))
    });
    let kept: String = drafts_of(&root)
        .into_iter()
        .map(|(_, bytes)| String::from_utf8(bytes).expect("a draft file"))
        .collect();
    assert!(
        kept.contains("A later thought"),
        "the words were kept: {kept}"
    );
    assert!(
        kept.contains("Check the pull request's second edit"),
        "with the finding it joined: {kept}"
    );

    // The branch is read with none of the pull request's own state: no mark, no
    // thread, no finding and nothing of its place.
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-branch-target")
                .is_some_and(|label| label.starts_with("Target main")),
            "the branch is reviewed against the default branch"
        );
        assert!(
            label_of(window, "proofread-file-indicator").is_some(),
            "the branch's files are read"
        );
        assert!(
            window.try_find("proofread-files-coverage").is_none(),
            "the pull request's mark did not follow the branch"
        );
        assert!(
            window.try_find("proofread-thread/github/1001").is_none()
                && window.try_find("proofread-threads-tab").is_none(),
            "the pull request's threads did not follow the branch"
        );
        assert!(
            !sees_part(window, "Check the pull request's second edit"),
            "the pull request's finding did not follow the branch"
        );
        assert!(
            window.try_find("proofread-file-filter-summary").is_none()
                && window.try_find("proofread-picker").is_none(),
            "the pull request's filter did not follow the branch"
        );
    })
    .expect("the branch review");

    // The pull request is left, not lost: the review picker still lists it and
    // returning shows exactly what belonged to it.
    let row = pull_request_row_id(cx, handle);
    cx.update_window(handle, |_, window, cx| window.click(row, cx))
        .expect("return to the pull request");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-branch-title").is_none()
            && label_of(window, "proofread-review-title").as_deref()
                == Some("Add the pull request reader")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 1 reviewed · 1 by you"),
            "the pull request keeps its mark"
        );
        assert_eq!(thread_tabs(window), ["Threads · 1"], "and its thread");
        assert!(
            support::change_indicator(window)
                .is_some_and(|label| label.starts_with("Change 2 of 3")),
            "and the place it was reading"
        );
    })
    .expect("the pull request again");
}

#[gpui_kit::test]
fn a_saved_local_checkout_that_cannot_be_opened_is_not_saved_again(cx: &mut TestAppContext) {
    let (fixture, _) = history_fixture();
    let root = Root::new();
    let missing = fixture.path().to_path_buf();
    let handle = open_app(cx, &root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.run_until_parked();
    drop(fixture);
    assert!(!missing.exists(), "the saved checkout no longer exists");

    let mut restarted = cx.new_app();
    let handle = open_app(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-repository-unusable").is_some()
    });
    let before = std::fs::read_to_string(root.state_file()).expect("the saved workspace");
    assert!(
        before.contains(&format!("\"worktree\": \"{}\"", missing.display()))
            && !before.contains("\"active\": null"),
        "the checkout was saved: {before}"
    );
    restarted
        .update_window(handle, |_, window, cx| {
            window.press("ctrl-b", cx);
            window.render_frame(cx);
        })
        .expect("hide the sidebar");
    restarted.run_until_parked();
    let saved = std::fs::read_to_string(root.state_file()).expect("the saved workspace");
    assert_ne!(saved, before, "the workspace was written");
    assert!(
        saved.contains("\"active\": null"),
        "a local checkout that cannot be opened is dropped, as before remote repositories: \
         {saved}"
    );
}
