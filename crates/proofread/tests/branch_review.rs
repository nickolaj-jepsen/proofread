//! UI integration tests: review a local branch without checking it out.
//!
//! Every test drives the production Proofread window: the chrome's compare
//! command, the searchable branch pickers it opens, the comparison band, the
//! mode choice, and the same keyboard bindings a reviewer has. Repositories are
//! temporary ones built with libgit2 around a diverged history, and their
//! durable state — checkout, refs, index, and every working file — is compared
//! byte for byte before and after the workflow.

mod support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};
use tempfile::TempDir;

/// A temporary real repository with a checked-out `main` and a diverged
/// `topic` that exists only as a branch.
struct Diverged {
    dir: TempDir,
    repository: git2::Repository,
    root: git2::Oid,
    main_tip: git2::Oid,
    topic_tip: git2::Oid,
}

/// ```text
/// root --- main-tip (checked out; adds target-only.txt)
///      \-- topic-tip (adds feature.txt, edits shared.txt)
/// ```
///
/// The checkout also carries a staged change, an unstaged edit, and an
/// untracked file, so "nothing was touched" is a claim about real work in
/// progress rather than a clean tree.
fn diverged() -> Diverged {
    let dir = TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    // `main` is the newest work, so it is the first row the history lists.
    let later = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520 + 3_600, 60),
    )
    .expect("a signature");

    let (root, main_tip, topic_tip) = {
        let write = |path: &str, content: &str| {
            let full = dir.path().join(path);
            std::fs::write(full, content).expect("a fixture file");
        };
        let commit_index = |message: &str, parents: &[&git2::Commit<'_>]| {
            let mut index = repository.index().expect("an index");
            index
                .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
                .expect("stage");
            index.write().expect("write the index");
            let tree = repository
                .find_tree(index.write_tree().expect("a tree"))
                .expect("the tree");
            repository
                .commit(Some("HEAD"), &later, &later, message, &tree, parents)
                .expect("a commit")
        };

        write("shared.txt", "one\ntwo\n");
        write("base.txt", "base\n");
        let root = commit_index("Open the workspace", &[]);
        let root_commit = repository.find_commit(root).expect("the root");

        let topic_tree = {
            let mut builder = repository.treebuilder(None).expect("a tree builder");
            for (path, content) in [
                ("shared.txt", "one\nTWO\n"),
                ("base.txt", "base\n"),
                ("feature.txt", "the proposal\n"),
            ] {
                let blob = repository.blob(content.as_bytes()).expect("a blob");
                builder.insert(path, blob, 0o100644).expect("an entry");
            }
            repository
                .find_tree(builder.write().expect("a tree"))
                .expect("the tree")
        };
        let topic_tip = repository
            .commit(
                Some("refs/heads/topic"),
                &signature,
                &signature,
                "Propose the feature",
                &topic_tree,
                &[&root_commit],
            )
            .expect("the topic commit");

        // A history that shares no commit with `main`.
        let orphan_tree = {
            let mut builder = repository.treebuilder(None).expect("a tree builder");
            let blob = repository.blob(b"unrelated\n").expect("a blob");
            builder
                .insert("orphan.txt", blob, 0o100644)
                .expect("an entry");
            repository
                .find_tree(builder.write().expect("a tree"))
                .expect("the tree")
        };
        repository
            .commit(
                Some("refs/heads/orphan"),
                &signature,
                &signature,
                "Start somewhere else",
                &orphan_tree,
                &[],
            )
            .expect("the orphan commit");

        write("target-only.txt", "landed on main\n");
        let main_tip = commit_index("Land unrelated work", &[&root_commit]);

        // Work in progress the review must not disturb.
        write("base.txt", "staged edit\n");
        let mut index = repository.index().expect("an index");
        index
            .add_path(Path::new("base.txt"))
            .expect("stage the edit");
        index.write().expect("write the index");
        write("shared.txt", "unstaged edit\n");
        write("scratch.txt", "untracked notes\n");
        (root, main_tip, topic_tip)
    };

    Diverged {
        dir,
        repository,
        root,
        main_tip,
        topic_tip,
    }
}

impl Diverged {
    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn head(&self) -> git2::Oid {
        self.repository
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

    fn index_bytes(&self) -> Vec<u8> {
        std::fs::read(self.repository.path().join("index")).expect("the index")
    }

    fn worktree_bytes(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect(self.path(), self.path(), &mut files);
        files.sort();
        files
    }

    /// Everything a review must leave alone, in one comparable value.
    fn durable_state(&self) -> DurableState {
        DurableState {
            head: self.head(),
            refs: self.refs(),
            index: self.index_bytes(),
            files: self.worktree_bytes(),
        }
    }
}

/// The checkout, refs, index, and working files of a repository.
#[derive(Debug, PartialEq, Eq)]
struct DurableState {
    head: git2::Oid,
    refs: Vec<(String, git2::Oid)>,
    index: Vec<u8>,
    files: Vec<(PathBuf, Vec<u8>)>,
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(directory).expect("a directory") {
        let path = entry.expect("an entry").path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            files.push((
                path.strip_prefix(root)
                    .expect("a relative path")
                    .to_path_buf(),
                std::fs::read(&path).expect("a file"),
            ));
        }
    }
}

fn short(oid: &git2::Oid) -> String {
    oid.to_string()[..7].to_owned()
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = cx
        .update(proofread::open)
        .expect("open the production Proofread window");
    handle
}

fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    window.click("proofread-open-repository", cx);
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

/// Run queued work until `done` observes the expected state.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window, &mut gpui_kit::App) -> bool,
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

fn label_of(window: &gpui_kit::Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

/// Whether a row of the changed-file list names this path.
fn list_names(window: &gpui_kit::Window, path: &str) -> bool {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .any(|row| row.label().is_some_and(|label| label.ends_with(path)))
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

/// Open the repository and wait for its history.
fn open_and_settle(cx: &mut TestAppContext, fixture: &Diverged) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 2
    });
    handle
}

/// Choose the target, then the feature, through the two pickers by pointer.
fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-compare-branches", cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    let target_row = format!("proofread-branch-target/refs/heads/{target}");
    settle_until(cx, handle, |window, _| {
        window.try_find(target_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(target_row.clone(), cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    let feature_row = format!("proofread-branch-feature/refs/heads/{feature}");
    settle_until(cx, handle, |window, _| {
        window.try_find(feature_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click(feature_row.clone(), cx);
    })
    .expect("choose the feature");
}

fn render_settled(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_local_branch_review_has_no_github_thread_interface(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        for id in [
            "proofread-discussion-toggle",
            "proofread-discussion-loading",
            "proofread-discussion-unsupported",
            "proofread-discussion-failed",
        ] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
        // The thread commands have nothing to act on and open nothing.
        for key in ["ctrl-alt-t", "ctrl-alt-n", "ctrl-alt-r"] {
            window.press(key, cx);
            window.render_frame(cx);
        }
        assert!(window.try_find("proofread-discussion-panel").is_none());
        assert!(window.try_find("proofread-reply-editor").is_none());
    })
    .expect("a branch review has no discussion");
}

#[gpui_kit::test]
fn a_branch_is_reviewed_from_its_merge_base_and_the_checkout_is_left_alone(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let before = fixture.durable_state();
    let handle = open_and_settle(cx, &fixture);

    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            label_of(window, "proofread-branch-target").as_deref(),
            Some(format!("Target main · {}", short(&fixture.main_tip)).as_str()),
            "the target revision is resolved and visible"
        );
        assert_eq!(
            label_of(window, "proofread-branch-feature").as_deref(),
            Some(format!("Feature topic · {}", short(&fixture.topic_tip)).as_str()),
            "the feature revision is resolved and visible"
        );
        assert_eq!(
            label_of(window, "proofread-branch-merge-base").as_deref(),
            Some(format!("Merge base {}", short(&fixture.root)).as_str()),
            "the merge base is resolved and visible"
        );
        assert_eq!(
            label_of(window, "proofread-comparison-target").as_deref(),
            Some(
                format!(
                    "merge base · {} → topic · {}",
                    short(&fixture.root),
                    short(&fixture.topic_tip)
                )
                .as_str()
            ),
            "the comparison states both of its sides"
        );
        assert_eq!(
            window.find("proofread-branch-mode/merge-base").checked(),
            Some(true),
            "merge base is the default mode"
        );
        assert_eq!(
            window.find("proofread-branch-mode/tip-to-tip").checked(),
            Some(false)
        );
        // The file list is the navigator and the diff shows the selected file
        // alone: the second file is one step away, not under the first.
        assert!(visible_label(window, "Collapse feature.txt"));
        assert!(visible_label(window, "the proposal"));
        assert!(!visible_label(window, "Collapse shared.txt"));
        window.press("]", cx);
        window.render_frame(cx);
        assert!(visible_label(window, "Collapse shared.txt"));
        assert!(!visible_label(window, "Collapse feature.txt"));
        assert!(
            !visible_label(window, "Collapse target-only.txt"),
            "what the target gained is not presented as the feature's edit"
        );
        assert!(
            !list_names(window, "target-only.txt"),
            "nor is it listed among the feature's files"
        );
    })
    .expect("the merge-base comparison");

    assert_eq!(
        fixture.durable_state(),
        before,
        "inspecting the branch changed no checkout, ref, index, or working file"
    );
}

#[gpui_kit::test]
fn tip_to_tip_is_an_explicit_choice_between_the_same_pinned_revisions(cx: &mut TestAppContext) {
    let fixture = diverged();
    let before = fixture.durable_state();
    let handle = open_and_settle(cx, &fixture);
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-branch-mode/tip-to-tip", cx);
    })
    .expect("choose tip to tip");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-branch-mode/tip-to-tip").checked(),
            Some(true)
        );
        assert_eq!(
            window.find("proofread-branch-mode/merge-base").checked(),
            Some(false)
        );
        assert_eq!(
            label_of(window, "proofread-comparison-target").as_deref(),
            Some(
                format!(
                    "main · {} → topic · {}",
                    short(&fixture.main_tip),
                    short(&fixture.topic_tip)
                )
                .as_str()
            ),
            "the comparison starts at the target's tip"
        );
        assert_eq!(
            label_of(window, "proofread-branch-target").as_deref(),
            Some(format!("Target main · {}", short(&fixture.main_tip)).as_str()),
            "both resolved revisions stay visible in either mode"
        );
        assert_eq!(
            label_of(window, "proofread-branch-merge-base").as_deref(),
            Some(format!("Merge base {}", short(&fixture.root)).as_str()),
            "the merge base is still shown for context"
        );
        assert!(visible_label(window, "Collapse feature.txt"));
        assert!(
            list_names(window, "target-only.txt"),
            "what the target gained is listed as a difference between the tips"
        );
        window.press("]", cx);
        window.press("]", cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "Collapse target-only.txt"),
            "and shown when its file is selected"
        );
        assert!(!visible_label(window, "Collapse feature.txt"));

        window.click("proofread-branch-mode/merge-base", cx);
    })
    .expect("the tip-to-tip comparison");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-branch-mode/merge-base").checked(),
            Some(true),
            "the reviewer can return to the default"
        );
    })
    .expect("back at the merge base");

    assert_eq!(
        fixture.durable_state(),
        before,
        "both modes left the checkout, refs, index, and working files alone"
    );
}

#[gpui_kit::test]
fn a_branch_review_can_be_started_and_switched_from_the_keyboard(cx: &mut TestAppContext) {
    let fixture = diverged();
    let before = fixture.durable_state();
    let handle = open_and_settle(cx, &fixture);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-history-pane", cx);
        window.press("ctrl-shift-d", cx);
        window.render_frame(cx);
        assert_eq!(
            support::picker_input(window)
                .expect("the target picker's query field")
                .focused(),
            Some(true),
            "the keyboard lands in the picker's search field"
        );
    })
    .expect("open the target picker from the keyboard");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-target/refs/heads/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.input("main", cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("choose the target");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-feature/refs/heads/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-branch-feature/refs/heads/main")
                .is_none(),
            "a branch is not offered as the feature of its own comparison"
        );
    })
    .expect("the feature picker");
    cx.update_window(handle, |_, window, cx| {
        window.input("topic", cx);
        window.press("enter", cx);
    })
    .expect("choose the feature");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-t", cx);
    })
    .expect("switch the mode from the keyboard");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-branch-mode/tip-to-tip").checked(),
            Some(true)
        );
        window.press("ctrl-shift-t", cx);
    })
    .expect("switch back from the keyboard");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });

    assert_eq!(fixture.durable_state(), before);
}

#[gpui_kit::test]
fn closing_a_branch_review_returns_to_the_commit_that_was_selected(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-commit-subject").as_deref() == Some("Land unrelated work")
    });
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-review").is_some()
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window.try_find("proofread-commit-subject").is_none(),
            "a branch review is not shown as a commit"
        );
        assert!(
            window.try_find("proofread-follow-file").is_some()
                && window.find("proofread-follow-file").disabled() == Some(true),
            "following one commit's file history does not apply to a branch"
        );
        window.press("ctrl-shift-f", cx);
        assert!(
            window.try_find("proofread-follow-band").is_none(),
            "the keyboard command cannot open a file scope on a branch either"
        );
    })
    .expect("the branch review");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-branch-exit", cx);
    })
    .expect("close the branch review");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-review").is_none()
            && label_of(window, "proofread-commit-subject").as_deref()
                == Some("Land unrelated work")
    });
}

#[gpui_kit::test]
fn choosing_a_commit_leaves_the_branch_review(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });

    // The commits are behind a disclosure of the review itself: the history
    // pane has given its place to the changed files.
    let commit = format!("proofread-branch-commit/{}", fixture.topic_tip);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-branch-commits-toggle", cx);
        window.click(commit.clone(), cx);
    })
    .expect("open the feature's commit");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-review").is_none()
            && label_of(window, "proofread-commit-subject").as_deref()
                == Some("Propose the feature")
    });
}

#[gpui_kit::test]
fn unrelated_histories_explain_why_there_is_no_merge_base_and_tip_to_tip_still_works(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    compare(cx, handle, "main", "orphan");

    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-detail-error")
            .is_some_and(|message| message.contains("no common ancestor"))
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-branch-mode/merge-base").checked(),
            Some(true),
            "the requested mode stays marked while it is unavailable"
        );
        assert!(
            window.try_find("proofread-file-indicator").is_none(),
            "no comparison is presented for a mode that could not be read"
        );
        window.click("proofread-branch-mode/tip-to-tip", cx);
    })
    .expect("the unavailable merge base");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
            && label_of(window, "proofread-branch-merge-base")
                .is_some_and(|label| label.contains("no commit") || label.contains("No merge base"))
    });
}
