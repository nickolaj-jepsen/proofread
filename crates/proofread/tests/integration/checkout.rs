//! UI integration tests: check out an existing local branch safely.
//!
//! Every test drives the production Proofread window — the chrome's checkout
//! command, the searchable branch picker it opens, and the workspace it leaves
//! behind — against temporary repositories created per test with libgit2. The
//! durable facts of every checkout are compared before and after the workflow:
//! `HEAD`, every ref, the index bytes, and the bytes of every working file. A
//! refusal is only accepted when those facts are unchanged, never because a
//! message said so.

use crate::support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};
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

    fn signature() -> git2::Signature<'static> {
        git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature")
    }

    /// Commit `files` on `HEAD`: a `None` value deletes the path.
    fn commit(&self, message: &str, files: &[(&str, Option<&str>)]) -> git2::Oid {
        let mut index = self.repository.index().expect("a fixture index");
        for (path, content) in files {
            let full = self.path().join(path);
            match content {
                Some(content) => {
                    if let Some(parent) = full.parent() {
                        std::fs::create_dir_all(parent).expect("a fixture directory");
                    }
                    std::fs::write(full, content).expect("a fixture file");
                    index
                        .add_path(Path::new(path))
                        .expect("stage a fixture file");
                }
                None => {
                    index
                        .remove_path(Path::new(path))
                        .expect("stage a fixture removal");
                }
            }
        }
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let parent = self
            .repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some("HEAD"),
                &Self::signature(),
                &Self::signature(),
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    /// Create the local branch `name` at `oid`, without checking it out.
    fn branch(&self, name: &str, oid: git2::Oid) {
        let commit = self.repository.find_commit(oid).expect("the branch commit");
        self.repository
            .branch(name, &commit, false)
            .expect("a local branch");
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

    /// Create an existing linked worktree on its own new branch at `at`.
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

    fn head(&self, at: &Path) -> git2::Oid {
        git2::Repository::open(at)
            .expect("the checkout")
            .head()
            .expect("a head")
            .target()
            .expect("a head target")
    }

    fn head_name(&self, at: &Path) -> Option<String> {
        let repository = git2::Repository::open(at).expect("the checkout");
        let head = repository.find_reference("HEAD").expect("HEAD");
        head.symbolic_target()
            .expect("a symbolic head")
            .map(str::to_owned)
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

    /// The durable state of one checkout, as a comparable snapshot.
    fn snapshot(&self, at: &Path) -> Snapshot {
        Snapshot {
            head: self.head(at),
            head_name: self.head_name(at),
            refs: self.refs(),
            index: self.index_bytes(at),
            worktree: self.worktree_bytes(at),
        }
    }
}

/// The durable state of a checkout opened directly, for fixtures that build
/// their layout by hand.
fn snapshot_at(path: &Path) -> Snapshot {
    let repository = git2::Repository::open(path).expect("the checkout");
    let head = repository
        .head()
        .expect("a head")
        .target()
        .expect("a target");
    let head_name = repository
        .find_reference("HEAD")
        .expect("HEAD")
        .symbolic_target()
        .expect("a symbolic head")
        .map(str::to_owned);
    let mut refs: Vec<(String, git2::Oid)> = repository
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
    let index = std::fs::read(repository.path().join("index")).expect("the index");
    let mut worktree = Vec::new();
    collect(path, path, &mut worktree);
    worktree.sort();
    Snapshot {
        head,
        head_name,
        refs,
        index,
        worktree,
    }
}

/// Initialise an unrelated repository at `path` with one commit.
fn unrelated_repository_at(path: &Path, branch: &str, subject: &str, file: &str) {
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(branch);
    let repository = git2::Repository::init_opts(path, &options).expect("an unrelated repository");
    std::fs::write(path.join(file), "another repository\n").expect("a file");
    let signature = Fixture::signature();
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

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    head: git2::Oid,
    head_name: Option<String>,
    refs: Vec<(String, git2::Oid)>,
    index: Vec<u8>,
    worktree: Vec<(PathBuf, Vec<u8>)>,
}

/// A repository with two commits on `main` and a `review` branch at the root.
fn checkout_fixture() -> (Fixture, git2::Oid, git2::Oid) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace",
        &[
            ("notes.txt", Some("alpha\n")),
            ("src/view.rs", Some("pub const WIDTH: f32 = 15.0;\n")),
        ],
    );
    let head = fixture.commit(
        "Split the workspace",
        &[("notes.txt", Some("alpha\nbeta\n"))],
    );
    fixture.branch("review", root);
    (fixture, root, head)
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
                "proofread-repository-head",
                "proofread-checkout-busy",
                "proofread-checkout-notice",
                "proofread-navigation-problem",
                "proofread-picker",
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

/// Open the checkout picker through the production command button.
fn open_checkout_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.click("proofread-checkout-branch", cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn checking_out_a_clean_local_branch_switches_the_checkout_and_reports_actual_state(
    cx: &mut TestAppContext,
) {
    let (fixture, root, head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The review branch's history is what the workspace inspects first, so the
    // switch is observable in the selection that survives it.
    cx.update_window(handle, |_, window, cx| {
        open_checkout_picker(window, cx);
    })
    .expect("open the checkout picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-checkout/refs/heads/review")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-checkout/refs/heads/review", cx);
    })
    .expect("choose the branch to check out");

    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch review"),
            "the chrome reports the branch that is actually checked out"
        );
        assert!(
            window.try_find("proofread-checkout-busy").is_none(),
            "the checkout is no longer in flight"
        );
        assert!(
            window.try_find("proofread-checkout-notice").is_none(),
            "a successful checkout has nothing to explain"
        );
    })
    .expect("render the checked-out workspace");

    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "HEAD names the branch that was chosen"
    );
    assert_eq!(
        fixture.head(fixture.path()),
        root,
        "the checkout stands at the branch's own commit"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("notes.txt")).expect("the working file"),
        "alpha\n",
        "the working tree is the branch's content"
    );
    assert_eq!(
        fixture.refs(),
        {
            let mut expected = vec![
                ("refs/heads/main".to_owned(), head),
                ("refs/heads/review".to_owned(), root),
            ];
            expected.sort();
            expected
        },
        "checking out an existing branch moves no ref and creates none"
    );
}

/// Open the checkout picker and choose `branch`, leaving the write running.
fn choose_checkout(cx: &mut TestAppContext, handle: AnyWindowHandle, branch: &str) {
    cx.update_window(handle, |_, window, cx| {
        open_checkout_picker(window, cx);
    })
    .expect("open the checkout picker");
    let row = format!("proofread-checkout/refs/heads/{branch}");
    settle_until(cx, handle, |window| window.try_find(row.clone()).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.click(row, cx);
    })
    .expect("choose the branch to check out");
    // The confirmation is applied as a deferred effect, so the running write is
    // observed in the frame after the click returns.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("proofread-checkout-busy").visible(),
            "the running checkout is named while it writes"
        );
    })
    .expect("render the running checkout");
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

/// The explanation the workspace shows for the last checkout attempt.
fn checkout_notice(window: &gpui_kit::Window) -> Option<String> {
    window
        .try_find("proofread-checkout-notice")
        .and_then(|element| element.label().map(str::to_owned))
}

#[gpui_kit::test]
fn staged_unstaged_and_untracked_work_refuse_and_are_left_exactly_as_they_were(
    cx: &mut TestAppContext,
) {
    let (fixture, _root, head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    for (case, expectation) in [
        ("staged changes", "staged"),
        ("unstaged changes", "unstaged"),
        ("untracked files", "untracked"),
    ] {
        // Each case puts one kind of local work in the way; nothing else about
        // the checkout changes.
        let notes = fixture.path().join("notes.txt");
        match case {
            "staged changes" => {
                std::fs::write(fixture.path().join("staged.txt"), "staged\n").expect("a file");
                let mut index = fixture.repository.index().expect("an index");
                index
                    .add_path(Path::new("staged.txt"))
                    .expect("stage a new file");
                index.write().expect("write the index");
            }
            "unstaged changes" => {
                std::fs::write(&notes, "alpha\nbeta\ngamma\n").expect("a modified file");
            }
            _ => {
                std::fs::write(fixture.path().join("draft.txt"), "draft\n").expect("a new file");
            }
        }
        let before = fixture.snapshot(fixture.path());

        choose_checkout(cx, handle, "review");
        settle_until(cx, handle, |window| checkout_notice(window).is_some());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let notice = checkout_notice(window).expect("the refusal is explained");
            assert!(
                notice.contains(expectation),
                "the refusal names {expectation}: {notice}"
            );
            assert!(
                notice.contains("Nothing was changed"),
                "the refusal promises what it did: {notice}"
            );
            assert_eq!(
                window.find("proofread-repository-head").label(),
                Some("branch main"),
                "the workspace still reports the branch that is checked out"
            );
        })
        .expect("the refused checkout");
        assert_eq!(
            fixture.snapshot(fixture.path()),
            before,
            "{case} must leave HEAD, refs, the index, and every file untouched"
        );

        // Clear this case's change so the next one starts from a clean checkout.
        fixture
            .repository
            .reset(
                &fixture
                    .repository
                    .find_commit(head)
                    .expect("the commit")
                    .into_object(),
                git2::ResetType::Mixed,
                None,
            )
            .expect("reset the fixture index");
        std::fs::remove_file(fixture.path().join("staged.txt")).ok();
        std::fs::remove_file(fixture.path().join("draft.txt")).ok();
        std::fs::write(&notes, "alpha\nbeta\n").expect("restore the tracked file");
    }
}

#[gpui_kit::test]
fn unrelated_ignored_output_does_not_block_checkout_and_is_preserved(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace",
        &[
            (".gitignore", Some("target/\n")),
            ("notes.txt", Some("alpha\n")),
        ],
    );
    fixture.commit(
        "Split the workspace",
        &[("notes.txt", Some("alpha\nbeta\n"))],
    );
    fixture.branch("review", root);
    std::fs::create_dir_all(fixture.path().join("target")).expect("an ignored directory");
    std::fs::write(fixture.path().join("target/build.log"), "build output\n")
        .expect("an ignored file");

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            checkout_notice(window),
            None,
            "ignored build output is not local work to carry"
        );
    })
    .expect("render the checked-out workspace");

    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "the branch was checked out"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("target/build.log")).expect("the ignored file"),
        "build output\n",
        "the ignored output was neither removed nor rewritten"
    );
}

#[gpui_kit::test]
fn an_ignored_path_the_target_tree_would_overwrite_refuses_and_keeps_its_bytes(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace",
        &[
            (".gitignore", Some("target/\n")),
            ("notes.txt", Some("alpha\n")),
        ],
    );
    // `feature` tracks a file under the ignored directory: checking it out
    // would overwrite the ignored file this checkout already holds.
    let signature = Fixture::signature();
    let root_commit = fixture
        .repository
        .find_commit(root)
        .expect("the root commit");
    let root_tree = root_commit.tree().expect("the root tree");
    let blob = fixture
        .repository
        .blob(b"generated by the branch\n")
        .expect("a blob");
    let mut target_tree = fixture
        .repository
        .treebuilder(None)
        .expect("a tree builder");
    target_tree
        .insert("build.log", blob, 0o100_644)
        .expect("a nested entry");
    let target_tree = target_tree.write().expect("a nested tree");
    let mut builder = fixture
        .repository
        .treebuilder(Some(&root_tree))
        .expect("a tree builder");
    builder
        .insert("target", target_tree, 0o040_000)
        .expect("a directory entry");
    let tree = builder.write().expect("a tree");
    let tree = fixture.repository.find_tree(tree).expect("the tree");
    fixture
        .repository
        .commit(
            Some("refs/heads/feature"),
            &signature,
            &signature,
            "Add generated output",
            &tree,
            &[&root_commit],
        )
        .expect("a commit on feature");
    let ignored = fixture.path().join("target/build.log");
    std::fs::create_dir_all(fixture.path().join("target")).expect("an ignored directory");
    std::fs::write(&ignored, "my own notes\n").expect("an ignored file");

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);
    let before = fixture.snapshot(fixture.path());

    choose_checkout(cx, handle, "feature");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("target/build.log"),
            "the refusal names the local content it would overwrite: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "no branch label is claimed for a refused switch"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "HEAD, refs, the index, and the ignored file are all untouched"
    );
    assert_eq!(
        std::fs::read_to_string(&ignored).expect("the ignored file"),
        "my own notes\n",
        "the ignored file keeps its bytes"
    );
}

#[gpui_kit::test]
fn a_branch_another_worktree_owns_opens_that_checkout_and_mutates_neither(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("owner", head);
    // The current checkout is dirty: opening another checkout is a read, so it
    // must not be blocked by this one's local work.
    std::fs::write(fixture.path().join("notes.txt"), "alpha\nbeta\nlocal\n")
        .expect("a modified file");
    let main_before = fixture.snapshot(fixture.path());
    let linked_before = fixture.snapshot(&linked);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "owner");
    settle_until(cx, handle, |window| {
        window.find("proofread-crumb-worktree").label() == Some("owner")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-crumb-worktree").label(),
            Some("owner"),
            "the checkout that already owns the branch is opened"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch owner"),
            "the opened checkout's own branch is reported"
        );
        let notice = checkout_notice(window).expect("the routing is explained");
        assert!(
            notice.contains("owner"),
            "the explanation names the worktree that owns the branch: {notice}"
        );
    })
    .expect("the opened checkout");

    assert_eq!(
        fixture.snapshot(fixture.path()),
        main_before,
        "the checkout the branch was asked for is untouched, dirty files included"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        linked_before,
        "the owning checkout is untouched"
    );
}

#[test]
fn a_cached_remote_ref_is_refused_by_the_checkout_command_itself() {
    let fixture = Fixture::empty();
    let root = fixture.commit("Root", &[("notes.txt", Some("alpha\n"))]);
    fixture.branch("review", root);
    fixture.cache_remote_ref("review", root);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());

    let opened = proofread_git::open(fixture.path());
    let summary = opened.summary().expect("an opened repository").clone();
    let request = proofread_git::CheckoutRequest::new(
        summary.path().to_path_buf(),
        summary.id().clone(),
        summary.head().clone(),
        summary.head_oid().map(str::to_owned),
        "refs/remotes/origin/review",
        root.to_string(),
    );
    let outcome = proofread_git::checkout_branch(request);
    let proofread_git::CheckoutOutcome::Refused { reason } = &outcome else {
        panic!("a cached remote ref must be refused, not acted on: {outcome:?}");
    };
    assert!(
        reason.contains("local branch"),
        "the refusal says which refs can be checked out: {reason}"
    );

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD did not move"
    );
    assert!(
        fixture
            .repository
            .find_reference("refs/heads/origin/review")
            .is_err(),
        "no local tracking branch was created"
    );
}

#[gpui_kit::test]
fn only_local_branches_are_offered_for_checkout(cx: &mut TestAppContext) {
    let (fixture, root, _head) = checkout_fixture();
    fixture.cache_remote_ref("release", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    cx.update_window(handle, |_, window, cx| {
        open_checkout_picker(window, cx);
    })
    .expect("open the checkout picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-checkout/refs/heads/review")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window
                .try_find("proofread-checkout/refs/remotes/origin/release")
                .is_none(),
            "a cached remote ref is not a checkout destination"
        );
        window.press("escape", cx);
    })
    .expect("the checkout picker offers local branches only");
    settle_until(cx, handle, |window| support::picker_input(window).is_none());

    // It stays review-only: the ref picker still lists it for inspection.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker from the keyboard");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/release")
            .is_some()
    });
}

#[gpui_kit::test]
fn a_checkout_refuses_an_externally_moved_head_and_shows_the_actual_state(cx: &mut TestAppContext) {
    let (fixture, root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // Another Git process switches this checkout while Proofread is showing it.
    fixture
        .repository
        .set_head("refs/heads/review")
        .expect("an external HEAD move");
    let mut options = git2::build::CheckoutBuilder::new();
    options.force();
    fixture
        .repository
        .checkout_head(Some(&mut options))
        .expect("an external checkout");
    let external = fixture.snapshot(fixture.path());
    assert_eq!(fixture.head(fixture.path()), root, "the fixture moved");

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("changed outside Proofread"),
            "the refusal names the external change: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch review"),
            "the workspace shows the branch that is actually checked out"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        external,
        "the refused request changed nothing beyond the external switch"
    );
}

#[gpui_kit::test]
fn a_target_branch_that_disappeared_refuses_and_leaves_no_optimistic_label(
    cx: &mut TestAppContext,
) {
    let (fixture, _root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The branch the picker listed is removed by another Git process.
    fixture
        .repository
        .find_reference("refs/heads/review")
        .expect("the branch")
        .delete()
        .expect("an external branch deletion");
    let external = fixture.snapshot(fixture.path());

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("review"),
            "the refusal names the branch that vanished: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the workspace reports the branch that is still checked out"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        external,
        "no ref was recreated and nothing else moved"
    );
}

#[gpui_kit::test]
fn a_running_checkout_defers_the_normal_window_close(cx: &mut TestAppContext) {
    let (fixture, _root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The write is started and the window is asked to close before the write
    // can report: a normal close must not release the window mid-write.
    choose_checkout(cx, handle, "review");
    let mut visual = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(
        !visual.simulate_close(),
        "the window stays open while the checkout is writing"
    );
    let notice = visual.update(|window, cx| {
        window.render_frame(cx);
        checkout_notice(window)
    });
    assert!(
        notice
            .as_deref()
            .is_some_and(|notice| notice.contains("stays open")),
        "the deferred close is explained: {notice:?}"
    );

    // The write finishes even though the close was requested mid-write, and the
    // close the reviewer asked for is then completed by the window's one close
    // guard itself: it asks every participant — this checkout write and the
    // workspace state save beside it — and removes the window only when none is
    // busy. A second close is therefore not needed, which is what the composed
    // single callback means; the durable fact below still proves the write was
    // not dropped with the close request.
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !visual.windows().is_empty() {
        visual.run_until_parked();
        if visual.windows().is_empty() {
            break;
        }
        let _ = visual
            .cx
            .update_window(handle, |_, window, cx| window.render_frame(cx));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        visual.windows().is_empty(),
        "the close the reviewer asked for completes once the checkout write finishes"
    );
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "the checkout finished rather than being dropped with the close request"
    );
}

#[gpui_kit::test]
fn an_occupied_checkout_completes_a_normal_close_without_a_state_store(cx: &mut TestAppContext) {
    let (fixture, root, _) = checkout_fixture();
    let (_owner, linked) = fixture.link_worktree("occupied", root);
    let before = fixture.snapshot(fixture.path());
    let owner_before = fixture.snapshot(&linked);
    // This ordinary library entry point has no store: persistence must not
    // incidentally supply the native command's missing completion signal.
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository");
    settle_until(cx, handle, |window| row_count(window) == 2);
    choose_checkout(cx, handle, "occupied");
    let mut visual = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(!visual.simulate_close(), "the owned command defers close");
    assert_eq!(visual.windows().len(), 1, "the window is not abandoned");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && !visual.windows().is_empty() {
        visual.run_until_parked();
        if !visual.windows().is_empty() {
            let _ = visual
                .cx
                .update_window(handle, |_, window, cx| window.render_frame(cx));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(
        visual.windows().is_empty(),
        "the owned handoff completes the close without a state writer or second click"
    );
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "the original checkout is untouched"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        owner_before,
        "the occupied owner is untouched"
    );
}

#[gpui_kit::test]
fn the_checkout_command_is_reachable_from_the_keyboard(cx: &mut TestAppContext) {
    let (fixture, root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-history-pane", cx);
        window.press("ctrl-shift-c", cx);
        window.render_frame(cx);
        let input = support::picker_input(window).expect("the checkout picker's query field");
        assert!(input.visible(), "the checkout picker opened");
        assert_eq!(
            input.focused(),
            Some(true),
            "the keyboard lands in the picker's search field"
        );
    })
    .expect("open the checkout picker from the keyboard");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-checkout/refs/heads/review")
            .is_some()
    });

    // Keyboard only: filter to the branch and confirm the highlighted row.
    cx.update_window(handle, |_, window, cx| {
        window.input("review", cx);
        window.press("enter", cx);
    })
    .expect("confirm the highlighted branch");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    assert_eq!(
        fixture.head(fixture.path()),
        root,
        "the keyboard path performed the same checkout"
    );
}

#[gpui_kit::test]
fn inspecting_a_branch_is_still_a_read_and_never_checks_it_out(cx: &mut TestAppContext) {
    let (fixture, _root, _head) = checkout_fixture();
    let before = fixture.snapshot(fixture.path());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The ref picker's own confirmation still inspects: choosing a branch there
    // is not the checkout command, even though both name the same branch.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker from the keyboard");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-ref/refs/heads/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/heads/review", cx);
    })
    .expect("inspect the branch");
    settle_until(cx, handle, |window| {
        window
            .find("proofread-repository-inspected")
            .label()
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "inspecting reports the checkout unchanged"
        );
    })
    .expect("render the inspected workspace");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "inspection changes no HEAD, ref, index entry, or working file"
    );
}

#[gpui_kit::test]
fn a_branch_whose_owning_checkout_disappeared_is_not_assumed_free(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let (checkout, linked) = fixture.link_worktree("owner", head);
    // The recorded checkout is gone: its ownership of the branch can no longer
    // be confirmed, so the branch is not silently reassigned.
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    let before = fixture.snapshot(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "owner");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("cannot be confirmed"),
            "the refusal does not assume the branch is free: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the checkout did not move to a branch of unconfirmed ownership"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "HEAD, refs, the index, and every file are untouched"
    );
    drop(checkout);
}

#[gpui_kit::test]
fn navigating_away_while_a_checkout_runs_does_not_abandon_or_misreport_it(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("owner", head);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);
    let other_before = fixture.snapshot(&linked);

    choose_checkout(cx, handle, "review");
    // The reviewer moves to another existing worktree while the write is still
    // running: the browsing context changes, the write does not.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-crumb-worktree", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker during the checkout");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/owner").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/owner", cx);
    })
    .expect("open the other worktree");

    settle_until(cx, handle, |window| {
        window.try_find("proofread-checkout-busy").is_none()
            && window.find("proofread-crumb-worktree").label() == Some("owner")
    });
    // The write finished in the checkout it belonged to, not in the context now
    // on screen, and the workspace still reports the checkout it shows.
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "the requested checkout completed in its own checkout"
    );
    assert_eq!(
        fixture.head_name(&linked).as_deref(),
        Some("refs/heads/owner"),
        "the checkout the reviewer moved to was not switched"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        other_before,
        "the checkout on screen is untouched"
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch owner"),
            "the branch shown belongs to the checkout shown"
        );
    })
    .expect("render the navigated workspace");
}

#[gpui_kit::test]
fn the_checkout_command_keeps_the_band_legible_at_the_minimum_window(cx: &mut TestAppContext) {
    let (fixture, _root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // The title bar's commands collapse into one button at this width, so
        // none is clipped or drawn over the branch; the checkout command stays
        // one press away, in that button's chooser.
        let commands = window.find("proofread-more-commands");
        assert!(commands.visible(), "the commands button stays visible");
        assert!(
            commands.bounds().right() <= window.viewport_size().width,
            "the button stays inside the window: {:?}",
            commands.bounds()
        );
        window.click("proofread-more-commands", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-command/checkout-branch")
                .is_some_and(|row| row.label() == Some("Check out branch… · Ctrl+Shift+C")),
            "the checkout command is offered by name and key"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        let head = window.find("proofread-repository-head");
        assert!(head.visible(), "the actual branch stays visible");
        assert_eq!(head.label(), Some("branch main"));
        assert!(
            head.bounds().right() <= window.viewport_size().width,
            "the actual branch stays inside the window: {:?}",
            head.bounds()
        );
    })
    .expect("render the minimum-width band");
}

#[gpui_kit::test]
fn choosing_the_branch_that_is_already_checked_out_explains_itself_and_changes_nothing(
    cx: &mut TestAppContext,
) {
    let (fixture, _root, _head) = checkout_fixture();
    let before = fixture.snapshot(fixture.path());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    cx.update_window(handle, |_, window, cx| {
        open_checkout_picker(window, cx);
    })
    .expect("open the checkout picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-checkout/refs/heads/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-checkout/refs/heads/main").checked(),
            Some(true),
            "the picker marks the branch this checkout already has"
        );
        window.click("proofread-checkout/refs/heads/main", cx);
    })
    .expect("choose the branch already checked out");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("already the branch checked out here"),
            "the refusal says the checkout already has this branch: {notice}"
        );
    })
    .expect("the answered request");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "asking for the branch already checked out changes nothing"
    );
}

#[gpui_kit::test]
fn a_checkout_in_the_middle_of_a_merge_refuses_and_changes_nothing(cx: &mut TestAppContext) {
    let (fixture, root, _head) = checkout_fixture();
    // A real conflicting merge: `side` also changes the file `main` changed
    // after their common ancestor, so merging it leaves conflicts behind.
    let root_commit = fixture
        .repository
        .find_commit(root)
        .expect("the root commit");
    let mut builder = fixture
        .repository
        .treebuilder(Some(&root_commit.tree().expect("the root tree")))
        .expect("a tree builder");
    let blob = fixture
        .repository
        .blob(b"other side\n")
        .expect("a conflicting blob");
    builder
        .insert("notes.txt", blob, 0o100_644)
        .expect("a conflicting entry");
    let tree = builder.write().expect("a tree");
    let tree = fixture.repository.find_tree(tree).expect("the tree");
    let signature = Fixture::signature();
    let side = fixture
        .repository
        .commit(
            Some("refs/heads/side"),
            &signature,
            &signature,
            "Other side",
            &tree,
            &[&root_commit],
        )
        .expect("a side commit");
    let annotated = fixture
        .repository
        .find_annotated_commit(side)
        .expect("an annotated commit");
    // A conflicted merge is reported through the index and the repository state,
    // not as an error from this call. The checkout options make libgit2 write
    // the merged result, conflicts included, into the working tree and index.
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.allow_conflicts(true);
    fixture
        .repository
        .merge(&[&annotated], None, Some(&mut checkout))
        .expect("the merge was attempted");
    assert_eq!(
        fixture.repository.state(),
        git2::RepositoryState::Merge,
        "the fixture is in the middle of a merge"
    );
    assert!(
        fixture
            .repository
            .index()
            .expect("the index")
            .has_conflicts(),
        "the fixture index holds conflict entries"
    );
    let before = fixture.snapshot(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-history-pane").is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-c", cx);
        window.render_frame(cx);
    })
    .expect("open the checkout picker from the keyboard");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-checkout/refs/heads/review")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-checkout/refs/heads/review", cx);
    })
    .expect("choose the branch");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("merge"),
            "the refusal names the unfinished operation: {notice}"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "the merge state, conflict entries, refs, HEAD, and files are untouched"
    );
}

/// Create a linked-worktree record by hand, exactly as Git stores it.
///
/// Used where Git's own API cannot express the name: a worktree's name is a
/// directory name under `.git/worktrees/`, and a legal Linux name can be bytes
/// that are not UTF-8.
fn record_worktree(repository: &git2::Repository, name: &std::ffi::OsStr, checkout: &Path) {
    use std::os::unix::ffi::OsStrExt as _;

    let admin = repository.path().join("worktrees").join(name);
    std::fs::create_dir_all(&admin).expect("a worktree administrative directory");
    std::fs::create_dir_all(checkout).expect("a checkout directory");
    std::fs::write(admin.join("commondir"), b"../..\n").expect("a commondir file");
    std::fs::write(
        admin.join("gitdir"),
        admin.join("gitdir").as_os_str().as_bytes(),
    )
    .expect("a placeholder");
    // `gitdir` points at the checkout's own `.git` file, which points back.
    std::fs::write(
        admin.join("gitdir"),
        format!("{}\n", checkout.join(".git").display()),
    )
    .expect("a gitdir file");
    std::fs::write(
        checkout.join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .expect("a checkout gitdir file");
}

#[gpui_kit::test]
fn a_worktree_name_git_cannot_represent_refuses_rather_than_freeing_the_branch(
    cx: &mut TestAppContext,
) {
    use std::os::unix::ffi::OsStringExt as _;

    let (fixture, root, _head) = checkout_fixture();
    // A checkout directory whose name is legal on Linux and not valid UTF-8.
    let holder = TempDir::new().expect("a temporary directory");
    let raw = std::ffi::OsString::from_vec(b"owner\xffname".to_vec());
    let checkout = holder.path().join(&raw);
    record_worktree(&fixture.repository, &raw, &checkout);
    std::fs::write(
        fixture
            .repository
            .path()
            .join("worktrees")
            .join(&raw)
            .join("HEAD"),
        b"ref: refs/heads/review\n",
    )
    .expect("a worktree HEAD");
    let recorded = std::fs::read(
        fixture
            .repository
            .path()
            .join("worktrees")
            .join(&raw)
            .join("HEAD"),
    )
    .expect("the recorded HEAD");
    let before = fixture.snapshot(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("cannot be confirmed"),
            "the unrepresentable owner is not treated as a free branch: {notice}"
        );
        assert!(
            notice.contains("UTF-8"),
            "the reason names the unrepresentable name: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the checkout that asked did not move"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "HEAD, refs, the index, and every file are untouched"
    );
    assert_eq!(
        std::fs::read(
            fixture
                .repository
                .path()
                .join("worktrees")
                .join(&raw)
                .join("HEAD")
        )
        .expect("the recorded HEAD"),
        recorded,
        "the unrepresentable owner's own HEAD is untouched"
    );
    assert!(
        fixture
            .repository
            .find_reference("refs/heads/review")
            .expect("the branch")
            .target()
            .is_some_and(|oid| oid == root),
        "the branch still names the commit it named before"
    );
}

#[gpui_kit::test]
fn a_detached_checkout_refuses_a_branch_another_worktree_owns(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("owner", head);
    // The current checkout is detached, which is exactly the state in which
    // libgit2's own publication-time occupancy check does not run.
    let detached = fixture.head(fixture.path());
    fixture
        .repository
        .set_head_detached(detached)
        .expect("a detached HEAD");
    assert_eq!(
        fixture.head_name(fixture.path()),
        None,
        "the fixture is detached"
    );
    let main_before = fixture.snapshot(fixture.path());
    let linked_before = fixture.snapshot(&linked);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "owner");
    settle_until(cx, handle, |window| {
        window.find("proofread-crumb-worktree").label() == Some("owner")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch owner"),
            "the checkout that owns the branch is opened"
        );
    })
    .expect("the opened checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        main_before,
        "the detached checkout and its HEAD are untouched"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        linked_before,
        "no second checkout claims the branch"
    );
    assert_eq!(
        fixture.head_name(&linked).as_deref(),
        Some("refs/heads/owner"),
        "exactly one checkout stands on the branch"
    );
}

#[gpui_kit::test]
fn a_branch_the_main_checkout_owns_is_opened_from_a_linked_checkout(cx: &mut TestAppContext) {
    let (fixture, root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("side", root);
    let main_before = fixture.snapshot(fixture.path());
    let linked_before = fixture.snapshot(&linked);

    // Review from the linked checkout, then ask for the branch the main
    // checkout already has.
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &linked);
    })
    .expect("open the linked checkout");
    settle_until(cx, handle, |window| row_count(window) == 2);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch side"),
            "the linked checkout is the one shown"
        );
    })
    .expect("render the linked checkout");

    choose_checkout(cx, handle, "main");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch main")
            && window.find("proofread-crumb-worktree").label() != Some("side")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(
            window.find("proofread-crumb-worktree").label(),
            Some("side"),
            "the checkout that owns the branch is opened instead"
        );
        let notice = checkout_notice(window).expect("the routing is explained");
        assert!(
            notice.contains("already checked out"),
            "the explanation names the ownership rule: {notice}"
        );
    })
    .expect("the opened main checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        main_before,
        "the main checkout, which already owns the branch, is untouched"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        linked_before,
        "the linked checkout that asked is untouched"
    );
    assert_eq!(
        fixture.head(fixture.path()),
        head,
        "the main checkout still stands where it did"
    );
}

#[gpui_kit::test]
fn a_linked_checkout_whose_main_checkout_cannot_be_identified_refuses(cx: &mut TestAppContext) {
    // A repository whose Git directory lives away from its main checkout, so
    // the main checkout cannot be located from the Git directory.
    let holder = TempDir::new().expect("a temporary directory");
    let main = holder.path().join("main");
    let store = holder.path().join("gitstore");
    let fixture = Fixture::empty();
    let root = fixture.commit("Root", &[("notes.txt", Some("alpha\n"))]);
    let head = fixture.commit("Second", &[("notes.txt", Some("alpha\nbeta\n"))]);
    std::fs::create_dir_all(&main).expect("a main checkout directory");
    std::fs::rename(fixture.repository.path(), &store).expect("move the Git directory");
    std::fs::write(main.join(".git"), format!("gitdir: {}\n", store.display()))
        .expect("a gitdir file");
    std::fs::rename(fixture.path().join("notes.txt"), main.join("notes.txt"))
        .expect("move the working file");

    // A linked checkout of that repository, somewhere else again.
    let linked_holder = TempDir::new().expect("a temporary directory");
    let linked = linked_holder.path().join("linked");
    {
        let repository =
            git2::Repository::open(&main).expect("the repository with a separate Git dir");
        {
            let commit = repository.find_commit(root).expect("the root commit");
            repository
                .branch("linked", &commit, false)
                .expect("a branch for the linked checkout");
        }
        let reference = repository
            .find_reference("refs/heads/linked")
            .expect("the linked branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        repository
            .worktree("linked", &linked, Some(&options))
            .expect("create a linked worktree");
    }

    let before = snapshot_at(&main);
    let linked_before = snapshot_at(&linked);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &linked);
    })
    .expect("open the linked checkout");
    // The branch that main owns is still in this checkout's list, and the
    // history read here covers both branches.
    settle_until(cx, handle, |window| row_count(window) == 2);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch linked"),
            "the linked checkout is the one shown"
        );
    })
    .expect("render the linked checkout");

    choose_checkout(cx, handle, "main");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("cannot be identified"),
            "the owner that cannot be located is named as such: {notice}"
        );
        assert!(
            notice.contains("cannot be confirmed"),
            "the branch is not assumed free: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch linked"),
            "the checkout that asked stays where it was"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        snapshot_at(&linked),
        linked_before,
        "the linked checkout is untouched"
    );
    assert_eq!(
        snapshot_at(&main),
        before,
        "the main checkout, whose ownership could not be confirmed, is untouched"
    );
    assert_eq!(
        snapshot_at(&main).head,
        head,
        "the main checkout still stands on its own branch"
    );
}

#[gpui_kit::test]
fn a_recorded_checkout_replaced_by_another_repository_refuses(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("owner", head);
    // The recorded checkout is replaced by an unrelated repository.
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    std::fs::create_dir_all(&linked).expect("recreate the directory");
    unrelated_repository_at(&linked, "elsewhere", "Another repository", "other.txt");
    let before = fixture.snapshot(fixture.path());
    let replaced_before = snapshot_at(&linked);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "owner");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("different repository") || notice.contains("cannot be confirmed"),
            "the replaced checkout is not treated as an owner: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the checkout that asked did not move"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        before,
        "HEAD, refs, the index, and every file of the asking checkout are untouched"
    );
    assert_eq!(
        snapshot_at(&linked),
        replaced_before,
        "the unrelated repository now at that path is untouched"
    );
}

#[gpui_kit::test]
fn a_head_lock_that_stops_the_publish_reports_the_state_it_left(cx: &mut TestAppContext) {
    let (fixture, root, head) = checkout_fixture();
    let before = fixture.snapshot(fixture.path());
    // Another process holds the `HEAD` lock. Neither the SAFE checkout's action
    // planning nor `set_head` looks for it, so the working tree and the index
    // move, publication cannot, and the workspace must report what is there.
    let lock = fixture.repository.path().join("HEAD.lock");
    std::fs::write(&lock, b"").expect("a HEAD lock");

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the failure is explained");
        assert!(
            notice.contains("could not be published"),
            "the notice names the step that failed: {notice}"
        );
        assert!(
            notice.contains("left as it is"),
            "the notice says the repository was read back: {notice}"
        );
        assert!(
            !notice.contains("Checked out"),
            "no success is claimed: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the workspace reports the branch actually checked out"
        );
    })
    .expect("the partially failed checkout");

    // The delta is the real one: `HEAD` and every ref are unchanged, the working
    // tree and the index are the target's, and nothing was rolled back.
    let after = fixture.snapshot(fixture.path());
    assert_eq!(after.head, before.head, "HEAD did not move");
    assert_eq!(after.head_name, before.head_name, "HEAD still names main");
    assert_eq!(after.refs, before.refs, "no ref moved or was created");
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("notes.txt")).expect("the working file"),
        "alpha\n",
        "the target tree was written before publication failed"
    );
    assert_ne!(
        after.index, before.index,
        "the index followed the working tree"
    );
    assert_eq!(
        fixture.head(fixture.path()),
        head,
        "the branch still stands where it did"
    );
    assert!(
        fixture
            .repository
            .find_reference("refs/heads/review")
            .expect("the branch")
            .target()
            .is_some_and(|oid| oid == root),
        "the branch that was requested is untouched"
    );
    std::fs::remove_file(&lock).ok();
}

#[gpui_kit::test]
fn an_index_lock_that_stops_the_publish_reports_the_state_it_left(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let before = fixture.snapshot(fixture.path());
    // Another process holds the index lock: libgit2 writes the working files
    // first and updates the index last, so this is a different partial state
    // from a held `HEAD` lock.
    let lock = fixture.repository.path().join("index.lock");
    std::fs::write(&lock, b"").expect("an index lock");

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    let notice = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let notice = checkout_notice(window).expect("the failure is explained");
            assert!(
                notice.contains("could not be switched")
                    || notice.contains("could not be published"),
                "the notice names the step that failed: {notice}"
            );
            assert_eq!(
                window.find("proofread-repository-head").label(),
                Some("branch main"),
                "the workspace reports the branch actually checked out"
            );
            notice
        })
        .expect("the partially failed checkout");

    // Record what this partial state actually is, rather than assuming it
    // matches the held-`HEAD`-lock case.
    let after = fixture.snapshot(fixture.path());
    assert_eq!(after.head, before.head, "HEAD did not move");
    assert_eq!(after.refs, before.refs, "no ref moved or was created");
    // libgit2 writes the working files first and the index last, so this partial
    // state differs from the held-`HEAD`-lock one: the files moved and the index
    // did not. Both are recorded as they are, not as either case would wish.
    assert!(
        after.worktree != before.worktree,
        "the working files were written before the index write failed: {notice}"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("notes.txt")).expect("the working file"),
        "alpha\n",
        "the target tree's content is on disk"
    );
    assert!(
        after.index == before.index,
        "the index write was the step that failed, so the index is unchanged"
    );
    assert_eq!(
        fixture.head(fixture.path()),
        head,
        "the branch still stands where it did"
    );
    std::fs::remove_file(&lock).ok();
}

#[gpui_kit::test]
fn checking_out_a_branch_whose_ref_moved_refuses_and_keeps_the_shown_commit(
    cx: &mut TestAppContext,
) {
    let (fixture, root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The branch moves to a different commit with *the same tree*: no working
    // file, index entry, or status can reveal it, so only the captured commit id
    // can.
    let root_commit = fixture
        .repository
        .find_commit(root)
        .expect("the root commit");
    let tree = root_commit.tree().expect("the root tree");
    let signature = Fixture::signature();
    // The new commit keeps the root commit as its first parent, which moving the
    // branch requires, and carries the root tree unchanged.
    let moved = fixture
        .repository
        .commit(
            Some("refs/heads/review"),
            &signature,
            &signature,
            "Same tree",
            &tree,
            &[&root_commit],
        )
        .expect("a same-tree commit");
    assert_ne!(moved, root, "the branch names another commit");
    assert_eq!(
        fixture
            .repository
            .find_commit(moved)
            .expect("the new commit")
            .tree_id(),
        fixture
            .repository
            .find_commit(root)
            .expect("the old commit")
            .tree_id(),
        "both commits carry identical trees"
    );
    let external = fixture.snapshot(fixture.path());

    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the refusal is explained");
        assert!(
            notice.contains("now points at"),
            "the refusal names the moved branch: {notice}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the workspace reports the branch actually checked out"
        );
    })
    .expect("the refused checkout");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        external,
        "an identical tree is not an excuse to check out a commit nobody was shown"
    );
}

#[gpui_kit::test]
fn a_late_checkout_outcome_does_not_replace_a_newer_repository_context(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let other = Fixture::empty();
    other.commit("Elsewhere", &[("other.txt", Some("other\n"))]);
    let other_before = other.snapshot(other.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The checkout is requested and, while it is still running, the reviewer
    // opens another repository: the write keeps running, the newer context wins.
    choose_checkout(cx, handle, "review");
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, other.path());
    })
    .expect("open the second repository while the checkout runs");
    settle_until(cx, handle, |window| {
        window.find("proofread-crumb-repository").label() == Some(other.display_name().as_str())
    });
    // Let the checkout finish, whatever it decided.
    settle_until(cx, handle, |window| {
        window.try_find("proofread-checkout-busy").is_none()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-crumb-repository").label(),
            Some(other.display_name().as_str()),
            "the repository the reviewer opened is still the one shown"
        );
        assert!(
            checkout_notice(window).is_none(),
            "a status from the other repository is not shown here: {:?}",
            checkout_notice(window)
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the branch shown belongs to the repository shown"
        );
    })
    .expect("the newer context");

    // The write itself was not abandoned: it completed in its own checkout.
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "the checkout finished in the repository that asked for it"
    );
    assert_eq!(
        fixture.head(fixture.path()),
        fixture
            .repository
            .find_reference("refs/heads/review")
            .expect("the review branch")
            .target()
            .expect("a branch target"),
        "the checkout stands on the branch's commit"
    );
    assert_eq!(
        other.snapshot(other.path()),
        other_before,
        "the repository the reviewer opened is untouched"
    );
    let _ = head;
}

/// Inspect `refs/heads/<branch>` through the production ref picker, without
/// letting queued work run first, so it can interleave with a running write.
fn inspect_ref_now(cx: &mut TestAppContext, handle: AnyWindowHandle, branch: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    let row = format!("proofread-ref/refs/heads/{branch}");
    cx.update_window(handle, |_, window, cx| {
        window.click(row, cx);
    })
    .expect("inspect the ref");
}

#[gpui_kit::test]
fn a_finished_checkout_refreshes_the_branch_beneath_a_newer_inspected_scope(
    cx: &mut TestAppContext,
) {
    let (fixture, root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The checkout is requested, and while it is still running the reviewer
    // asks to inspect a different branch of the *same* checkout.
    choose_checkout(cx, handle, "review");
    inspect_ref_now(cx, handle, "review");

    // The branch label must be the actual one, and the rows must be the scope
    // the reviewer chose — re-read from the state on disk after the write.
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
            && row_count(window) == 1
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch review"),
            "the label is what is on disk, not what was on disk when the write started"
        );
        let inspected = window
            .find("proofread-repository-inspected")
            .label()
            .expect("the inspected scope is still named")
            .to_owned();
        assert!(
            inspected.contains("review"),
            "the reviewer's own scope survived the checkout: {inspected}"
        );
        assert_eq!(
            row_count(window),
            1,
            "the rows are the inspected scope's, re-read after the write"
        );
        assert_eq!(
            window
                .find(proofread::identity::commit_row(
                    &proofread_review::ComparisonId::new(format!("git/{root}"))
                ))
                .selected(),
            Some(true),
            "the only commit of the re-read scope is the one selected"
        );
        assert!(
            !visible_label(window, "beta"),
            "no comparison from the abandoned rows is on screen"
        );
        assert!(
            visible_label(window, "alpha"),
            "the selected commit's actual content is shown"
        );
    })
    .expect("the refreshed workspace");

    // And nothing was left claiming the repository changed outside Proofread:
    // the next genuine checkout still works.
    choose_checkout(cx, handle, "main");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch main")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        if let Some(notice) = checkout_notice(window) {
            assert!(
                !notice.contains("changed outside Proofread"),
                "no spurious external-change claim: {notice}"
            );
        }
    })
    .expect("the second checkout");
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/main"),
        "the second checkout really did happen"
    );
}

#[gpui_kit::test]
fn a_late_occupied_answer_explains_itself_without_navigating_away(cx: &mut TestAppContext) {
    let (fixture, _root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("owner", head);
    let main_before = fixture.snapshot(fixture.path());
    let linked_before = fixture.snapshot(&linked);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The occupying answer arrives after the reviewer asked for a different
    // scope in this same checkout.
    choose_checkout(cx, handle, "owner");
    inspect_ref_now(cx, handle, "main");

    settle_until(cx, handle, |window| checkout_notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let notice = checkout_notice(window).expect("the answer is explained");
        assert!(
            notice.contains("already checked out in `owner`"),
            "the answer names the checkout that owns the branch: {notice}"
        );
        assert!(
            notice.contains("not opened"),
            "it says why that checkout was not opened: {notice}"
        );
        assert_eq!(
            window.find("proofread-crumb-worktree").label(),
            Some("this checkout"),
            "the reviewer was not navigated away from what they chose"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the label describes the checkout on screen"
        );
    })
    .expect("the answered request");
    assert_eq!(
        fixture.snapshot(fixture.path()),
        main_before,
        "the checkout that asked is untouched"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        linked_before,
        "the checkout that owns the branch is untouched"
    );
}

#[gpui_kit::test]
fn a_finished_checkout_does_not_take_over_the_sample_source(cx: &mut TestAppContext) {
    let (fixture, _root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The reviewer leaves the repository for the built-in sample while the
    // checkout is still running.
    choose_checkout(cx, handle, "review");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-open-sample", cx);
        window.render_frame(cx);
    })
    .expect("open the sample review");

    // The write finishes in its own checkout; the source on screen stays the
    // reviewer's choice.
    settle_until(cx, handle, |_| {
        fixture.head_name(fixture.path()).as_deref() == Some("refs/heads/review")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-source-sample").checked(),
            Some(true),
            "the built-in sample is still the source on screen"
        );
        assert_eq!(
            window.find("proofread-source-repository").checked(),
            Some(false),
            "the finished checkout did not switch the source back"
        );
    })
    .expect("the sample source after the write");
}

#[gpui_kit::test]
fn a_write_that_finishes_first_does_not_cancel_the_worktree_the_reviewer_chose(
    cx: &mut TestAppContext,
) {
    let (fixture, _root, head) = checkout_fixture();
    let (_checkout, linked) = fixture.link_worktree("owner", head);
    let linked_before = fixture.snapshot(&linked);

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The write starts, and the reviewer asks for another worktree of the same
    // repository before that write has reported.
    choose_checkout(cx, handle, "review");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-crumb-worktree", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    cx.update_window(handle, |_, window, cx| {
        // The ordering this test is about is observed, not assumed: the write
        // has not reached the disk yet when the worktree is chosen.
        assert_eq!(
            fixture.head_name(fixture.path()).as_deref(),
            Some("refs/heads/main"),
            "the write is still running when the reviewer asks for the worktree"
        );
        window.click("proofread-worktree/owner", cx);
    })
    .expect("choose the worktree");

    // The user's command is not lost: the worktree they asked for arrives, and
    // the write's own report does not cancel it.
    settle_until(cx, handle, |window| {
        window.find("proofread-crumb-worktree").label() == Some("owner")
            && window.try_find("proofread-checkout-busy").is_none()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-crumb-worktree").label(),
            Some("owner"),
            "the worktree the reviewer chose is the one shown"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch owner"),
            "the label belongs to the checkout on screen"
        );
        assert!(
            checkout_notice(window).is_none(),
            "no status from the other checkout is shown here: {:?}",
            checkout_notice(window)
        );
    })
    .expect("the chosen worktree");

    // The write still finished in the checkout that asked for it, and the one
    // the reviewer opened was not touched.
    assert_eq!(
        fixture.head_name(fixture.path()).as_deref(),
        Some("refs/heads/review"),
        "the requested checkout completed"
    );
    assert_eq!(
        fixture.snapshot(&linked),
        linked_before,
        "the opened worktree is unchanged"
    );
}

#[gpui_kit::test]
fn reopening_the_same_checkout_during_a_write_still_lands_the_actual_branch(
    cx: &mut TestAppContext,
) {
    let (fixture, root, _head) = checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 2);

    // The reviewer asks for the write, then reopens the very same checkout
    // through the production dialog before the write reports.
    choose_checkout(cx, handle, "review");
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            fixture.head_name(fixture.path()).as_deref(),
            Some("refs/heads/main"),
            "the write is still running when the reopen is submitted"
        );
        window.press("ctrl-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
    })
    .expect("ask to reopen the same repository");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-repository-open", cx);
    })
    .expect("reopen the same repository");

    // Whatever order the two reads land in, the branch shown is the one on disk.
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
            && row_count(window) == 2
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch review"),
            "the reopened checkout shows the branch that is actually checked out"
        );
        assert_eq!(
            row_count(window),
            2,
            "the rows are the repository's, read for the checkout on screen"
        );
    })
    .expect("the reopened checkout");

    // And the following checkout is a normal one, not a false external change.
    choose_checkout(cx, handle, "main");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch main")
    });
    assert_eq!(
        fixture.head(fixture.path()),
        fixture
            .repository
            .find_reference("refs/heads/main")
            .expect("the main branch")
            .target()
            .expect("a branch target"),
        "the following checkout switched to the branch it was asked for"
    );
    assert_ne!(
        fixture.head(fixture.path()),
        root,
        "the following checkout did not stay on the first branch"
    );
}

/// A repository whose `main` is a two-parent merge, with a `review` branch at
/// the root the checkout can switch to.
fn merge_checkout_fixture() -> (Fixture, git2::Oid, git2::Oid, git2::Oid) {
    let fixture = Fixture::empty();
    let root = fixture.commit("Open the workspace", &[("base.txt", Some("base\n"))]);
    let first = fixture.commit(
        "Add the main side",
        &[("main.txt", Some("main side only\n"))],
    );
    let root_commit = fixture
        .repository
        .find_commit(root)
        .expect("the root commit");
    // The second side exists only in the object store, so the checkout stays on
    // `main` and the merge is the commit the workspace selects first.
    let side_tree = {
        let mut builder = fixture
            .repository
            .treebuilder(Some(&root_commit.tree().expect("the root tree")))
            .expect("a tree builder");
        let blob = fixture
            .repository
            .blob(b"side branch only\n")
            .expect("a side blob");
        builder
            .insert("side.txt", blob, 0o100_644)
            .expect("a side entry");
        builder.write().expect("a side tree")
    };
    let side_tree = fixture.repository.find_tree(side_tree).expect("the tree");
    let signature = Fixture::signature();
    let second = fixture
        .repository
        .commit(
            Some("refs/heads/side"),
            &signature,
            &signature,
            "Add the side branch",
            &side_tree,
            &[&root_commit],
        )
        .expect("a side commit");
    // The merge names both parents and resolves to a tree no parent has.
    let merge_tree = {
        let mut builder = fixture
            .repository
            .treebuilder(Some(&root_commit.tree().expect("the root tree")))
            .expect("a tree builder");
        for (name, bytes) in [
            ("main.txt", b"main side only\n".as_slice()),
            ("side.txt", b"side branch only\n".as_slice()),
            ("merged.txt", b"resolution\n".as_slice()),
        ] {
            let blob = fixture.repository.blob(bytes).expect("a blob");
            builder
                .insert(name, blob, 0o100_644)
                .expect("a merge entry");
        }
        builder.write().expect("a merge tree")
    };
    let merge_tree = fixture.repository.find_tree(merge_tree).expect("the tree");
    let merge = {
        let first_commit = fixture
            .repository
            .find_commit(first)
            .expect("the main commit");
        let second_commit = fixture
            .repository
            .find_commit(second)
            .expect("the side commit");
        fixture
            .repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Merge the sides",
                &merge_tree,
                &[&first_commit, &second_commit],
            )
            .expect("a merge commit")
    };
    drop(side_tree);
    drop(merge_tree);
    drop(root_commit);
    fixture.branch("review", root);
    // Put the merge's tree into the working directory so the checkout under
    // test starts from a genuinely clean checkout.
    {
        let repository = git2::Repository::open(fixture.path()).expect("the checkout");
        let mut options = git2::build::CheckoutBuilder::new();
        options.force();
        repository
            .checkout_head(Some(&mut options))
            .expect("the merged tree in the working directory");
    }
    (fixture, merge, first, second)
}

#[gpui_kit::test]
fn a_checkout_behind_an_inspected_merge_keeps_the_scope_commit_and_chosen_parent(
    cx: &mut TestAppContext,
) {
    let (fixture, merge, first, second) = merge_checkout_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) >= 3);

    // An explicit ref scope, a selected merge commit, and its *second* parent as
    // the comparison's baseline.
    inspect_ref_now(cx, handle, "main");
    let comparison = proofread_review::ComparisonId::new(format!("git/{merge}"));
    let row = proofread::identity::commit_row(&comparison);
    settle_until(cx, handle, |window| window.try_find(row.clone()).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.click(row.clone(), cx);
        window.render_frame(cx);
    })
    .expect("select the merge");
    let choice = proofread::identity::parent_choice(&comparison, &second.to_string());
    settle_until(cx, handle, |window| {
        window.try_find(choice.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(choice.clone(), cx);
        window.render_frame(cx);
    })
    .expect("compare with the second parent");
    settle_until(cx, handle, |window| visible_label(window, "main side only"));

    // A clean checkout runs behind that inspected scope.
    choose_checkout(cx, handle, "review");
    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            fixture.head_name(fixture.path()).as_deref(),
            Some("refs/heads/review"),
            "the checkout really happened on disk"
        );
        let inspected = window
            .find("proofread-repository-inspected")
            .label()
            .expect("the inspected scope survives the checkout")
            .to_owned();
        assert!(
            inspected.contains("main"),
            "the reviewer's scope is still the one inspected: {inspected}"
        );
        assert_eq!(
            window.find(row.clone()).selected(),
            Some(true),
            "the selected merge commit is retained"
        );
        assert!(
            window.find(choice.clone()).selected() == Some(true)
                || window.find(choice.clone()).checked() == Some(true),
            "the chosen second parent is still the comparison's baseline"
        );
        assert!(
            visible_label(window, "main side only"),
            "the retained second-parent baseline's own side is still what is shown"
        );
        assert!(
            !visible_label(window, "side branch only"),
            "the first parent's side did not replace the chosen baseline"
        );
        assert!(
            window
                .find("proofread-comparison-target")
                .label()
                .is_some_and(|label| label.contains(&second.to_string()[..7])),
            "the band names the baseline the reviewer chose"
        );
    })
    .expect("the retained scope after the checkout");
    let _ = first;
}
