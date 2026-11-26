//! UI integration tests: navigate repositories, existing worktrees, and refs.
//!
//! Every test drives the production Proofread window: the chrome's breadcrumb,
//! its searchable pickers, the history rows, and the detail region, through the
//! same pointer and keyboard surfaces a reviewer has. Repositories are
//! temporary, created per test with libgit2 (including their linked worktrees),
//! and the durable state of every checkout is compared before and after the
//! workflow: inspecting a ref or opening another worktree changes nothing.

mod support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};
use tempfile::TempDir;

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

    /// Record a cached remote-tracking ref at `oid`.
    fn cache_remote_ref(&self, name: &str, oid: git2::Oid) {
        self.repository
            .reference(
                &format!("refs/remotes/origin/{name}"),
                oid,
                false,
                "a cached remote ref",
            )
            .expect("a cached remote-tracking ref");
    }

    fn head(&self, at: &Path) -> git2::Oid {
        git2::Repository::open(at)
            .expect("the checkout")
            .head()
            .expect("a head")
            .target()
            .expect("a head target")
    }

    fn refs(&self) -> Vec<(String, git2::Oid)> {
        let mut refs: Vec<(String, git2::Oid)> = self
            .repository
            .references()
            .expect("refs")
            .map(|reference| {
                let reference = reference.expect("a reference");
                (
                    reference.name().unwrap_or("").to_owned(),
                    reference.target().unwrap_or(git2::Oid::ZERO_SHA1),
                )
            })
            .collect();
        refs.sort();
        refs
    }

    fn index_bytes(&self, at: &Path) -> Vec<u8> {
        std::fs::read(
            git2::Repository::open(at)
                .expect("the checkout")
                .path()
                .join("index"),
        )
        .expect("the index")
    }

    fn worktree_bytes(&self, at: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect(at, at, &mut files);
        files.sort();
        files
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

/// Initialise an unrelated repository at `path` with one commit.
///
/// Used to prove that a worktree path replaced by another repository is never
/// adopted as part of the repository the reviewer is browsing.
fn unrelated_repository_at(path: &Path, branch: &str, subject: &str, file: &str) {
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(branch);
    let repository = git2::Repository::init_opts(path, &options).expect("an unrelated repository");
    std::fs::write(path.join(file), "another repository\n").expect("a file");
    let signature = git2::Signature::new(
        "Mallory",
        "mallory@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let mut index = repository.index().expect("an index");
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .expect("stage");
    let tree_id = index.write_tree().expect("a tree");
    index.write().expect("write the index");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository
        .commit(Some("HEAD"), &signature, &signature, subject, &tree, &[])
        .expect("an unrelated commit");
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = cx
        .update(proofread::open)
        .expect("open the production Proofread window");
    handle
}

/// Open `path` through the production command, its path field, and its Open button.
fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    window.click("proofread-open-repository", cx);
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

/// Run queued foreground work until `done` observes the expected state.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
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
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let diagnostics = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let ids = [
                "proofread-context",
                "proofread-crumb-repository",
                "proofread-crumb-worktree",
                "proofread-repository-head",
                "proofread-repository-inspected",
                "proofread-navigation-problem",
                "proofread-picker-search",
                "proofread-repository-unusable",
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

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

fn row_count(window: &gpui_kit::Window) -> usize {
    window.find_all_by_role(Role::ListItem).len()
}

fn open_worktree_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-crumb-worktree", cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn the_breadcrumb_names_the_repository_worktree_and_checked_out_branch(cx: &mut TestAppContext) {
    let (fixture, _commits) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-crumb-repository").label(),
            Some(fixture.display_name().as_str()),
            "the first crumb names the repository"
        );
        assert_eq!(
            window.find("proofread-crumb-worktree").label(),
            Some(fixture.display_name().as_str()),
            "the second crumb names the active worktree"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the third crumb states the branch actually checked out"
        );
        assert!(
            window.find("proofread-inspect-ref").visible(),
            "the checkout can be inspected without being changed"
        );
        assert_eq!(
            window.find("proofread-context").label(),
            Some(
                format!(
                    "{} · {} · branch main",
                    fixture.display_name(),
                    fixture.display_name()
                )
                .as_str()
            ),
            "the breadcrumb reads as one compact context"
        );
    })
    .expect("render the breadcrumb");
}

#[gpui_kit::test]
fn switching_to_an_existing_worktree_opens_its_review_context_without_moving_anything(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let linked_head_before = fixture.head(&linked);
    let index_before = fixture.index_bytes(fixture.path());
    let linked_index_before = fixture.index_bytes(&linked);
    let worktree_before = fixture.worktree_bytes(fixture.path());
    let linked_before = fixture.worktree_bytes(&linked);

    let main_row = format!("proofread-worktree/{}", fixture.display_name());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        open_worktree_picker(window, cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find(main_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find(main_row.clone()).checked(),
            Some(true),
            "the active worktree is marked in the picker"
        );
        assert_eq!(
            window.find("proofread-worktree/review").checked(),
            Some(false),
            "a worktree the workspace is not showing is not marked"
        );
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the linked worktree");

    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    // The default history is every available tip of the shared repository, so
    // the union of commits is unchanged; what changed is the checkout being
    // reviewed.
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-crumb-worktree").label(),
            Some("review"),
            "the breadcrumb names the checkout that is now active"
        );
        assert_eq!(
            window.find("proofread-crumb-repository").label(),
            Some(fixture.display_name().as_str()),
            "both checkouts remain one repository"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch review"),
            "the linked checkout's own branch is stated"
        );
        assert!(
            support::picker_input(window).is_none(),
            "choosing a destination closes the picker"
        );
    })
    .expect("render the switched context");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "the main checkout's HEAD is unchanged"
    );
    assert_eq!(
        fixture.head(&linked),
        linked_head_before,
        "the linked checkout's HEAD is unchanged"
    );
    assert_eq!(
        fixture.index_bytes(fixture.path()),
        index_before,
        "the main index is unchanged"
    );
    assert_eq!(
        fixture.index_bytes(&linked),
        linked_index_before,
        "the linked index is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(fixture.path()),
        worktree_before,
        "no file in the main checkout was touched"
    );
    assert_eq!(
        fixture.worktree_bytes(&linked),
        linked_before,
        "no file in the linked checkout was touched"
    );
}

#[gpui_kit::test]
fn inspecting_a_cached_remote_ref_navigates_its_history_and_leaves_the_branch_checked_out(
    cx: &mut TestAppContext,
) {
    let (fixture, [root, _, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let worktree_before = fixture.worktree_bytes(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-inspect-ref", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let row = window.find("proofread-ref/refs/remotes/origin/topic");
        assert_eq!(
            row.label(),
            Some(
                format!(
                    "Inspect origin/topic · {} · cached remote ref",
                    &root.to_string()[..7]
                )
                .as_str()
            ),
            "the picker row names the navigation, not a checkout"
        );
        window.click("proofread-ref/refs/remotes/origin/topic", cx);
    })
    .expect("inspect the cached remote ref");

    settle_until(cx, handle, |window| {
        window.find("proofread-repository-inspected").label() == Some("inspecting origin/topic")
    });
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the checkout's own branch is still stated separately"
        );
        assert_eq!(
            window
                .find(proofread::identity::commit_row(
                    &proofread_review::ComparisonId::new(format!("git/{root}"))
                ))
                .selected(),
            Some(true),
            "the inspected ref's tip is the selected commit"
        );
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Open the workspace")
        );

        // Returning to the checkout's history is its own navigation.
        window.click("proofread-stop-inspecting", cx);
    })
    .expect("return to the checked-out branch");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-repository-inspected").is_none(),
            "no ref is being inspected any more"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
    })
    .expect("the checkout's history is back");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(fixture.path()),
        worktree_before,
        "no working file was touched"
    );
}

#[gpui_kit::test]
fn a_missing_worktree_is_reported_and_the_current_checkout_stays_usable(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        open_worktree_picker(window, cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let missing = window.find("proofread-worktree/review");
        let label = missing.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("unavailable"),
            "the picker says the checkout cannot be opened: {label}"
        );
        window.click("proofread-worktree/review", cx);
    })
    .expect("try the missing worktree");

    settle_until(cx, handle, |window| {
        window.try_find("proofread-navigation-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let problem = window.find("proofread-navigation-problem");
        assert_eq!(problem.role(), Some(Role::Alert));
        let label = problem.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("review"),
            "the failure names the checkout that could not be opened: {label}"
        );
        assert_eq!(
            row_count(window),
            3,
            "the current checkout's history remains usable"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the failed switch did not replace the active context"
        );
        assert_eq!(
            window.find("proofread-crumb-worktree").label(),
            Some(fixture.display_name().as_str())
        );
    })
    .expect("the preserved context");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD is unchanged"
    );
}

#[gpui_kit::test]
fn closing_a_picker_restores_focus_and_keeps_the_selected_context_marked(cx: &mut TestAppContext) {
    let (fixture, [root, _, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-history-pane", cx);
        assert_eq!(window.find("proofread-history-pane").focused(), Some(true));
        // The picker is reachable from the keyboard wherever focus sits.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window)
                .expect("picker query")
                .visible()
        );
    })
    .expect("open the worktree picker from the keyboard");
    let main_row = format!("proofread-worktree/{}", fixture.display_name());
    settle_until(cx, handle, |window| {
        window.try_find(main_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find(main_row.clone()).checked(),
            Some(true),
            "the active worktree is marked in the picker"
        );
        window.press("escape", cx);
    })
    .expect("dismiss the picker");
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-history-pane").focused(),
            Some(true),
            "dismissing the picker returns focus to the region that opened it"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the selected context did not change"
        );
        let first_row = window.find(proofread::identity::commit_row(
            &proofread_review::ComparisonId::new(format!(
                "git/{}",
                fixture.repository.head().unwrap().target().unwrap()
            )),
        ));
        assert_eq!(
            first_row.selected(),
            Some(true),
            "the persistent selection is still marked"
        );
    })
    .expect("the restored workspace");

    // The same picker is a keyboard path: the command opens it from wherever
    // focus sits, and Escape dismisses it back to the region that opened it.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window).is_some(),
            "the ref picker opens from the keyboard"
        );
        window.press("escape", cx);
    })
    .expect("open and dismiss the ref picker from the keyboard");
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-history-pane").focused(),
            Some(true),
            "dismissing the keyboard-opened picker restores focus"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "opening a picker changes nothing until a destination is chosen"
        );
    })
    .expect("the restored workspace after the keyboard picker");
}

#[gpui_kit::test]
fn changing_ref_clears_the_previous_comparison_before_the_new_one_is_ready(
    cx: &mut TestAppContext,
) {
    let (fixture, [root, second, _]) = history_fixture();
    fixture.cache_remote_ref("one", root);
    fixture.cache_remote_ref("two", second);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-commit-subject").is_some()
    });

    // Inspect the first ref, then ask for the second before the first result
    // can be shown: only the current request may reach the detail region.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-inspect-ref", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/one")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/one", cx);
    })
    .expect("inspect the first ref");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-inspected").label() == Some("inspecting origin/one")
    });
    settle_until(cx, handle, |window| row_count(window) == 1);

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker from the keyboard");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/two")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/two", cx);
    })
    .expect("inspect the second ref");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-inspected").label() == Some("inspecting origin/two")
    });
    cx.update_window(handle, |_, window, _| {
        // The detail region never pairs the newly inspected ref with the
        // abandoned ref's commit: it is either cleared while the new history is
        // read, or already showing the new ref's own tip.
        let subject = window
            .try_find("proofread-commit-subject")
            .and_then(|element| element.label().map(str::to_owned));
        assert!(
            subject.as_deref() != Some("Open the workspace"),
            "the abandoned ref's comparison no longer describes the detail region: {subject:?}"
        );
    })
    .expect("the cleared detail region");
    settle_until(cx, handle, |window| row_count(window) == 2);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Split the workspace"),
            "the current ref's tip is shown"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
    })
    .expect("the current ref's context");
}

#[gpui_kit::test]
fn a_detached_head_is_stated_beside_the_ref_being_inspected(cx: &mut TestAppContext) {
    let (fixture, [root, second, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    fixture
        .repository
        .set_head_detached(second)
        .expect("detach the fixture HEAD");
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some(format!("detached at {}", &second.to_string()[..7]).as_str()),
            "a detached checkout says so instead of naming a branch"
        );
    })
    .expect("the detached checkout");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-inspect-ref", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/topic", cx);
    })
    .expect("inspect the cached remote ref");
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some(format!("detached at {}", &second.to_string()[..7]).as_str()),
            "the detached checkout stays stated while a ref is inspected"
        );
        assert_eq!(
            window.find("proofread-repository-inspected").label(),
            Some("inspecting origin/topic")
        );
    })
    .expect("the detached context");
}

#[gpui_kit::test]
fn the_repository_picker_searches_repositories_opened_in_this_session(cx: &mut TestAppContext) {
    let (first, _commits) = history_fixture();
    let second = Fixture::empty();
    second.commit("Another repository", &[("README.md", "# Another\n")]);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, first.path());
    })
    .expect("open the first repository");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(second.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the second repository");
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-crumb-repository").label(),
            Some(second.display_name().as_str())
        );
    })
    .expect("the second repository");

    // Both repositories are offered by name; typing narrows the picker to the
    // first one, and choosing that row returns to it without retyping a path.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-crumb-repository", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(first.display_name().as_str(), cx);
        window.render_frame(cx);
        assert_eq!(
            support::picker_input(window).expect("picker query").value(),
            Some(first.display_name().as_str())
        );
    })
    .expect("search the first repository by name");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(format!("proofread-repository/{}", second.path().display()))
                .is_none()
        );
        support::assert_highlighted(
            window,
            &format!("proofread-repository/{}", first.path().display()),
        );
        window.press("enter", cx);
    })
    .expect("confirm the first repository by name");
    settle_until(cx, handle, |window| {
        window.find("proofread-crumb-repository").label() == Some(first.display_name().as_str())
    });
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the reopened repository's checkout is stated"
        );
    })
    .expect("the first repository again");
}

#[gpui_kit::test]
fn an_explicitly_chosen_ref_is_stated_even_at_the_checked_out_commit(cx: &mut TestAppContext) {
    let (fixture, [_, _, head]) = history_fixture();
    fixture.cache_remote_ref("main", head);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-repository-inspected").is_none(),
            "opening a repository with a remote ref on the checked-out commit inspects nothing"
        );
    })
    .expect("no phantom inspection");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-inspect-ref", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/main", cx);
    })
    .expect("choose the cached ref at the same commit");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-repository-inspected")
            .and_then(|element| element.label().map(str::to_owned))
            .as_deref()
            == Some("inspecting origin/main")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the actual branch stays stated separately"
        );
        assert_eq!(
            row_count(window),
            3,
            "the explicit scope's own history is shown"
        );
    })
    .expect("the explicit same-commit inspection");
}

#[gpui_kit::test]
fn keyboard_search_confirms_the_matching_worktree(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let linked_head_before = fixture.head(&linked);
    let bytes_before = fixture.worktree_bytes(&linked);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .unwrap();
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-history-pane", cx);
        window.press("ctrl-shift-w", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::picker_input(window)
                .expect("picker query")
                .focused(),
            Some(true)
        );
        window.input("review", cx);
    })
    .unwrap();
    // Subscriptions are deferred: leave the window update before asserting.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            support::picker_input(window).expect("picker query").value(),
            Some("review")
        );
        assert!(
            window
                .try_find(format!("proofread-worktree/{}", fixture.display_name()))
                .is_none(),
            "typing removes the nonmatching main checkout"
        );
        support::assert_highlighted(window, "proofread-worktree/review");
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.find("proofread-crumb-worktree").label() == Some("review")
    });
    settle_until(cx, handle, |window| row_count(window) == 3);
    assert_eq!(fixture.refs(), refs_before);
    assert_eq!(fixture.head(fixture.path()), head_before);
    assert_eq!(fixture.head(&linked), linked_head_before);
    assert_eq!(fixture.worktree_bytes(&linked), bytes_before);
}

#[gpui_kit::test]
fn keyboard_search_inspects_the_matching_cached_ref_not_head(cx: &mut TestAppContext) {
    let (fixture, [root, _, head]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    fixture.cache_remote_ref("main", head);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .unwrap();
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("proofread-repository-inspected").is_none());
        window.press("ctrl-shift-b", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::picker_input(window)
                .expect("picker query")
                .focused(),
            Some(true)
        );
        window.input("origin/topic", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-ref-head").is_none(),
            "HEAD is not a match for origin/topic"
        );
        assert!(
            window
                .try_find("proofread-ref/refs/remotes/origin/main")
                .is_none()
        );
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/topic");
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-repository-inspected")
            .and_then(|e| e.label().map(str::to_owned))
            .as_deref()
            == Some("inspecting origin/topic")
    });
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Open the workspace")
        );
    })
    .unwrap();
    assert_eq!(fixture.refs(), refs_before);
    assert_eq!(fixture.head(fixture.path()), head_before);
}

#[gpui_kit::test]
fn keyboard_picker_moves_the_highlight_and_keeps_same_oid_inspection_explicit(
    cx: &mut TestAppContext,
) {
    let (fixture, [root, _, head]) = history_fixture();
    fixture.cache_remote_ref("main", head);
    fixture.cache_remote_ref("topic", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .unwrap();
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("proofread-repository-inspected").is_none());
        window.click("proofread-history-pane", cx);
        window.press("ctrl-shift-b", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        // Physical key pairs exercise the normal binding/input-handler route.
        for key in ["o", "r", "i", "g", "i", "n"] {
            window.press(key, cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/main");
        window.press("down", cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/topic");
        window.press("up", cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/main");
        // Standard Command clears its query before dismissing the modal.
        window.press("escape", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(support::picker_input(window).unwrap().value(), Some(""));
        window.press("escape", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("proofread-history-pane").focused(), Some(true));
        window.press("ctrl-shift-b", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| support::picker_input(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.input("origin/main", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/main");
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-repository-inspected")
            .and_then(|e| e.label().map(str::to_owned))
            .as_deref()
            == Some("inspecting origin/main")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
        assert_eq!(fixture.head(fixture.path()), head);
    })
    .unwrap();
}

#[gpui_kit::test]
fn choosing_a_worktree_that_became_another_repository_keeps_the_current_context(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let worktree_before = fixture.worktree_bytes(fixture.path());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    // The catalog lists the linked checkout while it still belongs here.
    cx.update_window(handle, |_, window, cx| {
        // The keyboard command is not affected by the closing overlay.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });

    // The path is replaced by an unrelated repository before the stale row is
    // chosen.
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    unrelated_repository_at(&linked, "intruder", "Intruder commit", "intruder.txt");
    let intruder_head = git2::Repository::open(&linked)
        .expect("the replacement repository")
        .head()
        .expect("a head")
        .target()
        .expect("a head target");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the stale worktree row");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-navigation-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let notice = window
            .find("proofread-navigation-problem")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            notice.contains("no longer belongs"),
            "the refusal explains the replaced path: {notice}"
        );
        assert_eq!(
            row_count(window),
            3,
            "the current checkout's history is still shown"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the active branch did not change"
        );
        assert_eq!(
            window.find("proofread-crumb-repository").label(),
            Some(fixture.display_name().as_str())
        );
        assert!(
            !visible_label(window, "Intruder commit"),
            "no commit from the other repository is shown"
        );
    })
    .expect("the preserved context");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(fixture.path()),
        worktree_before,
        "no working file was touched"
    );
    assert_eq!(
        git2::Repository::open(&linked)
            .expect("the replacement repository")
            .head()
            .expect("a head")
            .target(),
        Some(intruder_head),
        "the other repository is unchanged"
    );
}

#[gpui_kit::test]
fn a_separate_git_dir_repository_never_offers_a_neighbouring_repository_as_main(
    cx: &mut TestAppContext,
) {
    let root = TempDir::new().expect("a temporary root");
    let other = root.path().join("other");
    {
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("unrelated");
        let repository =
            git2::Repository::init_opts(&other, &options).expect("an unrelated repository");
        let signature = git2::Signature::new(
            "Mallory",
            "mallory@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let empty = repository
            .treebuilder(None)
            .expect("a tree builder")
            .write()
            .expect("an empty tree");
        let tree = repository.find_tree(empty).expect("tree");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Unrelated repository",
                &tree,
                &[],
            )
            .expect("an unrelated commit");
    }
    let gitdir = other.join("separate-a.gitdir");
    let mut options = git2::RepositoryInitOptions::new();
    options.bare(true).initial_head("main");
    let repository =
        git2::Repository::init_opts(&gitdir, &options).expect("the separate git directory");
    repository
        .config()
        .expect("config")
        .set_bool("core.bare", false)
        .expect("core.bare=false");
    let main = root.path().join("main-a");
    std::fs::create_dir_all(&main).expect("the main checkout");
    std::fs::write(main.join(".git"), format!("gitdir: {}\n", gitdir.display()))
        .expect("the main checkout's .git file");
    let main_repository = git2::Repository::open_ext(
        &main,
        git2::RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&std::ffi::OsStr>(),
    )
    .expect("the main checkout");
    std::fs::write(main.join("notes.txt"), "main checkout\n").expect("a file");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let mut index = main_repository.index().expect("an index");
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .expect("stage");
    let tree_id = index.write_tree().expect("a tree");
    index.write().expect("write the index");
    let tree = main_repository.find_tree(tree_id).expect("tree");
    main_repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Main checkout",
            &tree,
            &[],
        )
        .expect("a main commit");
    let head = main_repository.head().unwrap().peel_to_commit().unwrap();
    main_repository
        .branch("topic", &head, false)
        .expect("a topic branch");
    let reference = main_repository
        .find_reference("refs/heads/topic")
        .expect("the topic ref");
    let linked = root.path().join("linked-a");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    main_repository
        .worktree("linked-a", &linked, Some(&options))
        .expect("a linked worktree");

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &linked);
    })
    .expect("open the linked checkout");
    settle_until(cx, handle, |window| row_count(window) > 0);
    cx.update_window(handle, |_, window, cx| {
        // The keyboard command is not affected by the closing overlay.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/linked-a").is_some()
            || window
                .try_find("proofread-picker-catalog-problem")
                .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-worktree/other").is_none(),
            "the neighbouring repository is not offered as this repository's main checkout"
        );
        let problem = window
            .try_find("proofread-picker-catalog-problem")
            .and_then(|element| element.label().map(str::to_owned))
            .unwrap_or_default();
        assert!(
            problem.contains("main checkout cannot be identified"),
            "the picker explains the missing main checkout: {problem}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch topic"),
            "the linked checkout's own branch is stated"
        );
    })
    .expect("the separate-git-dir catalog");
}

#[gpui_kit::test]
fn confirming_head_while_the_catalog_is_loading_leaves_both_pickers_usable(
    cx: &mut TestAppContext,
) {
    // Eight linked checkouts make the catalog read (one open per checkout) much
    // slower than the first history page, so the HEAD confirmation below lands
    // while it is still in flight — the reviewer's reproduction.
    let (fixture, [root, _, head]) = history_fixture();
    let mut checkouts = Vec::new();
    for index in 0..8 {
        let (checkout, path) = fixture.link_worktree(&format!("review{index}"), head);
        checkouts.push((checkout, path));
    }
    fixture.cache_remote_ref("tiny", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");

    // As soon as the first history page is on screen — with the catalog read
    // still outstanding — confirm HEAD in the ref picker.
    settle_until(cx, handle, |window| row_count(window) > 0);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window).is_some(),
            "the ref picker is reachable while the catalog is still loading"
        );
        assert!(
            window.try_find("proofread-ref-head").is_some(),
            "the default history is offered without the catalog"
        );
        window.press("enter", cx);
    })
    .expect("confirm HEAD during the catalog read");
    // Effects are drained outside the window update before the next assertion.
    cx.run_until_parked();
    settle_until(cx, handle, |window| support::picker_input(window).is_none());

    // The catalog read was neither cancelled nor allowed to go stale: the ref
    // picker filters an actual cached ref.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input("origin/tiny", cx);
    })
    .expect("search the ref picker");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-ref/refs/remotes/origin/tiny")
                .is_some(),
            "the catalog's cached ref is offered after confirming HEAD"
        );
        assert!(
            window.try_find("proofread-ref-head").is_none(),
            "the search narrowed the destinations"
        );
        // Confirming closes the picker and inspects the ref through the
        // catalog the in-flight read delivered.
        window.press("enter", cx);
    })
    .expect("confirm the searched ref");
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-repository-inspected")
            .and_then(|element| element.label().map(str::to_owned))
            .as_deref()
            == Some("inspecting origin/tiny")
    });

    cx.update_window(handle, |_, window, cx| {
        // The keyboard command is not affected by the closing overlay.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review0").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        for index in 0..8 {
            assert!(
                window
                    .try_find(format!("proofread-worktree/review{index}"))
                    .is_some(),
                "the linked checkout review{index} is listed"
            );
        }
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "confirming HEAD changed neither the scope nor the checkout"
        );
        assert!(
            window.try_find("proofread-picker-empty-worktree").is_none(),
            "the worktree picker is not stuck in its loading state"
        );
    })
    .expect("the catalog arrived");

    assert!(checkouts.iter().all(|(_, path)| path.exists()));
}

/// The local chrome keeps its controls inside the band at the sizes it targets.
fn assert_chrome_fits(window: &gpui_kit::Window, context: &str, inspecting: bool) {
    let band = window.find("proofread-titlebar").bounds();
    let mut ids = vec![
        "proofread-crumb-repository",
        "proofread-crumb-worktree",
        "proofread-repository-head",
    ];
    if inspecting {
        // Active inspection is the widest variant of the local chrome: the
        // inspected ref and its Stop control replace the Inspect button.
        ids.push("proofread-repository-inspected");
        ids.push("proofread-stop-inspecting");
        assert!(
            window.try_find("proofread-inspect-ref").is_none(),
            "{context}: the Inspect action is replaced while a ref is inspected"
        );
        assert_eq!(
            window.find("proofread-repository-inspected").label(),
            Some("inspecting origin/topic"),
            "{context}: the inspected ref is stated"
        );
        assert_eq!(
            window.find("proofread-stop-inspecting").label(),
            Some("Stop inspecting")
        );
        // The two facts the minimum band must still carry legibly: the actual
        // branch and a recognisable inspected-ref label (not a clipped glyph).
        let rem = window.rem_size();
        assert!(
            window.try_find("proofread-title").is_none(),
            "{context}: the wordmark yields to navigation at the minimum window"
        );
        let rems = |value: f32| rem * value;
        assert!(
            window.find("proofread-repository-head").bounds().size.width >= rems(3.),
            "{context}: the actual branch keeps a readable lane"
        );
        assert!(
            window
                .find("proofread-repository-inspected")
                .bounds()
                .size
                .width
                >= rems(5.),
            "{context}: the inspected ref keeps a readable lane"
        );
    } else {
        ids.push("proofread-inspect-ref");
    }
    ids.push("proofread-open-sample");
    ids.push("proofread-plugins");
    for id in ids {
        let target = window.find(id);
        assert!(target.visible(), "{context}: {id} is visible");
        let bounds = target.bounds();
        assert!(
            bounds.left() >= band.left() - px(1.) && bounds.right() <= band.right() + px(1.),
            "{context}: {id} stays inside the chrome band: {bounds:?} in {band:?}"
        );
        assert!(
            bounds.size.width > px(0.),
            "{context}: {id} keeps a readable width"
        );
    }
    assert!(
        window.find("proofread-history-pane").visible()
            && window.find("proofread-detail-pane").visible(),
        "{context}: the breadcrumb does not consume a pane"
    );
}

#[gpui_kit::test]
fn the_local_breadcrumb_fits_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let (fixture, [root, _, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("proofread-title").visible(),
            "the comfortable default window keeps the wordmark"
        );
    })
    .expect("the default window");
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_chrome_fits(window, "minimum window", false);
    })
    .expect("the minimum window without an inspection");

    // Inspect a cached ref through the production picker, then exercise the
    // widest chrome variant at both sizes.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-inspect-ref", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/topic", cx);
    })
    .expect("inspect the cached ref");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-repository-inspected").is_some()
    });

    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_chrome_fits(window, "minimum window with an inspected ref", true);
    })
    .expect("the minimum window while inspecting");

    let zoomed = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(
        zoomed,
        gpui_kit::size(px(800.), px(600.)),
        "20 px rem makes the 40x30 rem minimum 800x600"
    );
    cx.simulate_window_resize(handle, zoomed);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_chrome_fits(window, "800x600 minimum at 20px rem while inspecting", true);
    })
    .expect("the zoomed window while inspecting");
}
