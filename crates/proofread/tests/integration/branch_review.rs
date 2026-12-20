use crate::support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};
use tempfile::TempDir;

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

    fn durable_state(&self) -> DurableState {
        DurableState {
            head: self.head(),
            refs: self.refs(),
            index: self.index_bytes(),
            files: self.worktree_bytes(),
        }
    }
}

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
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    support::run_command(window, cx, "switch repository");
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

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

fn list_names(window: &gpui_kit::Window, path: &str) -> bool {
    window.find_all_by_role(Role::ListItem).iter().any(|row| {
        // A row's name may go on to say more: ", changed since your last read".
        row.label()
            .is_some_and(|label| label.ends_with(path) || label.contains(&format!("{path}, ")))
    })
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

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

fn compare(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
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
            "proofread-discussion-loading",
            "proofread-discussion-unsupported",
            "proofread-discussion-failed",
        ] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
        window.press("t", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-thread-notice").is_none());
        assert!(window.try_find("proofread-reply-editor").is_none());
        assert!(
            !window
                .find_all_by_role(gpui_kit::Role::Tab)
                .iter()
                .any(|tab| tab
                    .label()
                    .is_some_and(|label| label.starts_with("Threads"))),
            "a local review has no Threads tab"
        );
        window.press("secondary-k", cx);
        window.render_frame(cx);
        window.input("thread", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        for row in ["next-thread", "refresh-discussion"] {
            let label = window
                .find(format!("proofread-command/{row}"))
                .label()
                .unwrap_or_default()
                .to_string();
            assert!(
                label.contains("Unavailable: A branch review and a commit have no threads"),
                "{row}: {label}"
            );
        }
        window.press("escape", cx);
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
        ensure_comparison(window, cx);
        assert_eq!(
            support::pinned_side(window, "Target").as_deref(),
            Some(format!("Target main · {}", short(&fixture.main_tip)).as_str()),
            "the target revision is resolved and visible"
        );
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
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
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/merge-base"
            )),
            Some(true),
            "merge base is the default mode"
        );
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/tip-to-tip"
            )),
            Some(false)
        );
        support::read_single_file(window, cx);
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
        ensure_comparison(window, cx);
        support::choose_reading(window, cx, "proofread-branch-mode/tip-to-tip");
    })
    .expect("choose tip to tip");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    render_settled(cx, handle);

    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/tip-to-tip"
            )),
            Some(true)
        );
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/merge-base"
            )),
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
            support::pinned_side(window, "Target").as_deref(),
            Some(format!("Target main · {}", short(&fixture.main_tip)).as_str()),
            "both resolved revisions stay visible in either mode"
        );
        assert_eq!(
            label_of(window, "proofread-branch-merge-base").as_deref(),
            Some(format!("Merge base {}", short(&fixture.root)).as_str()),
            "the merge base is still shown for context"
        );
        support::show_files_tab(window, cx);
        assert!(visible_label(window, "Collapse feature.txt"));
        assert!(
            list_names(window, "target-only.txt"),
            "what the target gained is listed as a difference between the tips"
        );
        close_comparison(window, cx);
        window.press("]", cx);
        window.press("]", cx);
        window.render_frame(cx);
        assert!(
            visible_label(window, "Collapse target-only.txt"),
            "and shown when its file is selected"
        );
        assert!(!visible_label(window, "Collapse feature.txt"));

        ensure_comparison(window, cx);
        support::choose_reading(window, cx, "proofread-branch-mode/merge-base");
    })
    .expect("the tip-to-tip comparison");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/merge-base"
            )),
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
        window.click("proofread-list-column", cx);
        window.press("secondary-shift-d", cx);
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
        window.press("secondary-shift-t", cx);
    })
    .expect("switch the mode from the keyboard");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/tip-to-tip"
            )),
            Some(true)
        );
        window.press("secondary-shift-t", cx);
    })
    .expect("switch back from the keyboard");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });

    assert_eq!(fixture.durable_state(), before);
}

#[gpui_kit::test]
fn the_repository_name_leaves_a_branch_review_for_the_commit_that_was_selected(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-commit-subject").as_deref() == Some("Land unrelated work")
    });
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window.try_find("proofread-commit-subject").is_none(),
            "a branch review is not shown as a commit"
        );
        assert!(
            !support::has_file_history_button(window),
            "following one commit's file history is not offered on a branch"
        );
        let row = support::command_label(window, cx, "follow the file", "follow-file")
            .expect("the palette lists the command");
        assert!(
            row.contains("A branch review has no commit to follow a file through."),
            "and the palette says why: {row}"
        );
        window.press("secondary-shift-f", cx);
        assert!(
            window.try_find("proofread-follow-band").is_none(),
            "the keyboard command cannot open a file scope on a branch either"
        );
    })
    .expect("the branch review");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-titlebar-repository", cx);
    })
    .expect("go back to the repository by its name");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
            && label_of(window, "proofread-commit-subject").as_deref()
                == Some("Land unrelated work")
    });
}

#[gpui_kit::test]
fn the_commit_returned_to_carries_none_of_the_branch_review_s_marks(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());

    click_commit(cx, handle, &fixture.t1, "Topic one");
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && window
                .try_find("proofread-file-reviewed/base.txt")
                .is_some()
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-file-reviewed/base.txt", cx);
        window.render_frame(cx);
    })
    .expect("mark base.txt reviewed");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        let footer = label_of(window, "proofread-files-coverage").unwrap_or_default();
        assert!(
            footer.starts_with("1 of ") && footer.contains("1 by you"),
            "the review's base.txt is marked: {footer:?}"
        );
    })
    .expect("the mark");

    support::write_finding_on(cx, handle, 2);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Why the feature is needed", cx);
        window.press("secondary-enter", cx);
    })
    .expect("write a finding");
    settle_until(cx, handle, |window, _| {
        visible_label(window, "Findings · 1")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let row = window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .find(|row| row.visible() && row.label().is_some_and(|label| label.ends_with("t2.txt")))
            .expect("the t2.txt row");
        let center = row.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .expect("read another file");
    cx.run_until_parked();
    let place = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-file-indicator")
        })
        .expect("the reading position")
        .expect("a file on screen");
    assert_eq!(
        place, "File 2 of 2",
        "the review was being read on a file other than its first before leaving: {place:?}"
    );
    support::write_finding_on(cx, handle, 2);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("A thought not yet kept", cx);
    })
    .expect("type in the composer");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-titlebar-repository", cx);
    })
    .expect("go back to the repository by its name");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
            && label_of(window, "proofread-commit-subject").as_deref() == Some("Topic one")
            && (visible_label(window, "Collapse base.txt")
                || visible_label(window, "Expand base.txt"))
    });

    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-file-reviewed/base.txt")
                .is_none()
                && window.try_find("proofread-file-mark/base.txt").is_none(),
            "the commit's header offers no Reviewed control and says nothing was reviewed"
        );
        assert!(
            visible_label(window, "Collapse base.txt"),
            "the commit's file is open, not collapsed by a mark that is not the commit's"
        );
        let cards: Vec<String> = window
            .elements()
            .into_iter()
            .filter(|element| element.visible())
            .filter_map(|element| element.label().map(str::to_owned))
            .filter(|label| label.starts_with("Your finding on"))
            .collect();
        assert!(
            cards.is_empty(),
            "no finding card is left on the commit: {cards:?}"
        );
        assert!(
            window.try_find("proofread-composer").is_none(),
            "the review's composer is not drawn on the commit"
        );
    })
    .expect("the commit returned to");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-titlebar-review", cx);
    })
    .expect("return to the review");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-file-indicator").is_some()
            && label_of(window, "proofread-files-coverage")
                .is_some_and(|footer| footer.starts_with("1 of ") && footer.contains("1 by you"))
    });
    cx.update_window(handle, |_, window, _| {
        let footer = label_of(window, "proofread-files-coverage").unwrap_or_default();
        assert!(
            footer.starts_with("1 of ") && footer.contains("1 by you"),
            "the branch's mark is back: {footer:?}"
        );
        assert!(
            visible_label(window, "Findings · 1"),
            "the branch's finding is back"
        );
        assert_eq!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some(place.as_str()),
            "the review lands where it was left, not on its first file"
        );
        assert_ne!(
            label_of(window, "proofread-file-indicator").as_deref(),
            Some("File 1 of 2"),
            "and that place is not the comparison's first file"
        );
    })
    .expect("back in the review");
}

#[gpui_kit::test]
fn opening_a_commit_in_the_history_leaves_the_branch_review(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });

    cx.update_window(handle, |_, window, cx| {
        support::show_commits(window, cx);
    })
    .expect("open the commits");
    support::open_commit_in_history(cx, handle, &fixture.topic_tip.to_string());
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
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
        ensure_comparison(window, cx);
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/merge-base"
            )),
            Some(true),
            "the requested mode stays marked while it is unavailable"
        );
        assert!(
            window.try_find("proofread-file-indicator").is_none(),
            "no comparison is presented for a mode that could not be read"
        );
        support::choose_reading(window, cx, "proofread-branch-mode/tip-to-tip");
    })
    .expect("the unavailable merge base");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").is_some()
            && label_of(window, "proofread-branch-merge-base")
                .is_some_and(|label| label.contains("no commit") || label.contains("No merge base"))
    });
}

fn commit_to(
    fixture: &Diverged,
    reference: &str,
    parents: &[git2::Oid],
    files: &[(&str, &str)],
) -> git2::Oid {
    let repository = &fixture.repository;
    let signature = git2::Signature::new(
        "Grace",
        "grace@example.com",
        &git2::Time::new(1_709_550_000, 0),
    )
    .expect("a signature");
    let mut builder = repository.treebuilder(None).expect("a tree builder");
    for (path, content) in files {
        let blob = repository.blob(content.as_bytes()).expect("a blob");
        builder.insert(path, blob, 0o100644).expect("an entry");
    }
    let tree = repository
        .find_tree(builder.write().expect("a tree"))
        .expect("the tree");
    let parents: Vec<git2::Commit<'_>> = parents
        .iter()
        .map(|oid| repository.find_commit(*oid).expect("a parent"))
        .collect();
    let parents: Vec<&git2::Commit<'_>> = parents.iter().collect();
    let id = repository
        .commit(None, &signature, &signature, "Pushed", &tree, &parents)
        .expect("the commit");
    repository
        .reference(reference, id, true, "pushed")
        .expect("move the ref");
    id
}

#[gpui_kit::test]
fn a_branch_made_after_the_repository_was_opened_is_offered_by_the_chooser(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    fixture
        .repository
        .reference("refs/heads/made-later", fixture.topic_tip, true, "made")
        .expect("a branch made while Proofread is open");
    let before = fixture.durable_state();
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    settle_until(cx, handle, |window, _| {
        window
            .try_find("proofread-branch-target/refs/heads/made-later")
            .is_some()
    });
    assert_eq!(fixture.durable_state(), before, "a lookup changes nothing");
}

fn tick(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn notice(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-revision-notice")
}

fn reviewing_topic(cx: &mut TestAppContext, fixture: &Diverged) -> AnyWindowHandle {
    let handle = open_and_settle(cx, fixture);
    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    handle
}

#[gpui_kit::test]
fn a_rewritten_feature_and_a_moved_target_are_announced_in_their_own_words(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert!(
            notice(window).is_none(),
            "a review that has not moved says nothing"
        );
    })
    .expect("quiet");

    let rewritten = commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.root],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "amended\n"),
        ],
    );
    let landed = commit_to(
        &fixture,
        "refs/heads/main",
        &[fixture.main_tip],
        &[
            ("shared.txt", "one\ntwo\n"),
            ("base.txt", "base\n"),
            ("target-only.txt", "landed on main\n"),
            ("more.txt", "x\n"),
        ],
    );
    tick(cx, handle);
    let expected = format!(
        "The feature branch was rewritten: {} → {} · The target branch moved: {} → {} (1 new commit)",
        short(&fixture.topic_tip),
        short(&rewritten),
        short(&fixture.main_tip),
        short(&landed)
    );
    settle_until(cx, handle, |window, _| {
        notice(window).as_deref() == Some(expected.as_str())
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            !notice(window).unwrap().contains("new commits"),
            "a rewrite is not called new commits"
        );
        assert_eq!(
            support::pinned_side(window, "Target").as_deref(),
            Some(format!("Target main · {}", short(&fixture.main_tip)).as_str()),
            "the review is still pinned to the target it was read at"
        );
    })
    .expect("announced");
}

#[gpui_kit::test]
fn a_deleted_branch_is_said_and_offers_no_update(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    fixture
        .repository
        .find_reference("refs/heads/topic")
        .expect("topic")
        .delete()
        .expect("delete the branch");
    tick(cx, handle);
    let expected = format!(
        "The feature branch topic was deleted: this review stays at {} and has nothing to update to.",
        short(&fixture.topic_tip)
    );
    settle_until(cx, handle, |window, _| {
        notice(window).as_deref() == Some(expected.as_str())
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window.try_find("proofread-revision-update").is_none(),
            "there is nothing to update to"
        );
        window.press("secondary-shift-u", cx);
        window.render_frame(cx);
        assert_eq!(
            notice(window).as_deref(),
            Some("A branch of this review was deleted, so there is nothing to update to."),
            "the key says plainly why nothing happens"
        );
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
            Some(format!("Feature topic · {}", short(&fixture.topic_tip)).as_str()),
            "the review stays where it was"
        );
    })
    .expect("deleted");
}

#[gpui_kit::test]
fn a_newer_revision_stays_announced_in_the_header_until_the_review_is_updated(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    let first = commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window.try_find("proofread-revision-dismiss").is_none(),
            "the announcement cannot be put aside"
        );
        assert!(
            window.try_find("proofread-revision-behind").is_none(),
            "there is no quiet indication standing in for it"
        );
        window.press("secondary-b", cx);
        window.render_frame(cx);
        window.press("secondary-b", cx);
        window.render_frame(cx);
    })
    .expect("announced");
    tick(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(notice(window).is_some(), "it stays across later checks");
    })
    .expect("still announced");

    let second = commit_to(
        &fixture,
        "refs/heads/topic",
        &[first],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v3\n"),
        ],
    );
    tick(cx, handle);
    let expected = format!(
        "The feature branch moved: {} → {} (2 new commits)",
        short(&fixture.topic_tip),
        short(&second)
    );
    settle_until(cx, handle, |window, _| {
        notice(window).as_deref() == Some(expected.as_str())
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx);
    })
    .expect("update the review");
    settle_until(cx, handle, |window, _| {
        notice(window).is_none() && window.try_find("proofread-update-summary").is_some()
    });
}

#[gpui_kit::test]
fn an_update_that_cannot_be_read_leaves_the_old_review_untouched_and_can_be_tried_again(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    let pushed = commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());

    let hex = pushed.to_string();
    let object = fixture
        .path()
        .join(".git/objects")
        .join(&hex[..2])
        .join(&hex[2..]);
    let bytes = std::fs::read(&object).expect("the loose commit");
    std::fs::remove_file(&object).expect("remove it");

    let before = cx
        .update_window(handle, |_, window, _| {
            (
                label_of(window, "proofread-comparison-target"),
                label_of(window, "proofread-file-indicator"),
                visible_label(window, "the proposal"),
            )
        })
        .expect("before");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx)
    })
    .expect("update");
    settle_until(cx, handle, |window, _| {
        notice(window).is_some_and(|text| text.starts_with("The review could not be updated:"))
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            notice(window)
                .unwrap()
                .ends_with("It is still at the revisions you were reading.")
        );
        assert_eq!(
            (
                label_of(window, "proofread-comparison-target"),
                label_of(window, "proofread-file-indicator"),
                visible_label(window, "the proposal"),
            ),
            before,
            "the old comparison is on screen, untouched"
        );
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
            Some(format!("Feature topic · {}", short(&fixture.topic_tip)).as_str())
        );
        assert!(window.try_find("proofread-update-summary").is_none());
    })
    .expect("failed");

    std::fs::write(&object, bytes).expect("restore the object");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx)
    })
    .expect("try again");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
            Some(format!("Feature topic · {}", short(&pushed)).as_str())
        );
        assert!(notice(window).is_none());
    })
    .expect("updated");
}

#[gpui_kit::test]
fn the_update_is_reached_and_chosen_from_the_keyboard_alone(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    let pushed = commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        let mut reached = false;
        for _ in 0..80 {
            window.render_frame(cx);
            if window
                .try_find("proofread-revision-update")
                .is_some_and(|button| button.focused() == Some(true))
            {
                reached = true;
                break;
            }
            window.press("tab", cx);
        }
        assert!(
            reached,
            "Update review is reachable with Tab and shows focus"
        );
        window.press("enter", cx);
    })
    .expect("choose Update review");
    settle_until(cx, handle, |window, _| {
        support::pinned_side(window, "Feature").as_deref()
            == Some(format!("Feature topic · {}", short(&pushed)).as_str())
    });
}

#[gpui_kit::test]
fn an_update_still_being_read_never_lands_on_a_review_the_reviewer_moved_on_from(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx);
        ensure_comparison(window, cx);
        support::choose_reading(window, cx, "proofread-branch-mode/tip-to-tip");
    })
    .expect("both commands");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    cx.run_until_parked();
    std::thread::sleep(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        window.render_frame(cx);
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
            Some(format!("Feature topic · {}", short(&fixture.topic_tip)).as_str()),
            "the review is still at the pinned revision, in the mode just chosen"
        );
        assert!(window.try_find("proofread-update-summary").is_none());
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/tip-to-tip"
            )),
            Some(true)
        );
    })
    .expect("the old update did not land");
}

#[gpui_kit::test]
fn the_diff_keeps_half_the_window_for_a_local_review_with_the_announcement_showing(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
    );
    commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let half = window.viewport_size().height / 2.;
        let body = window.find("diff-body").bounds().size.height;
        assert!(
            body >= half,
            "the diff body keeps half the window with the announcement showing: {body:?} of {:?}",
            window.viewport_size().height
        );
    })
    .expect("measured");
}

#[gpui_kit::test]
fn a_check_asked_for_says_when_nothing_moved_and_a_further_move_replaces_the_announcement(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    support::run_command_via(cx, handle, "Check for a newer revision");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-revision-checked").as_deref()
            == Some("Checked just now: the branches are where this review is pinned.")
    });

    let first = commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    let one = format!(
        "The feature branch moved: {} → {} (1 new commit)",
        short(&fixture.topic_tip),
        short(&first)
    );
    settle_until(cx, handle, |window, _| {
        notice(window).as_deref() == Some(one.as_str())
    });
    let second = commit_to(
        &fixture,
        "refs/heads/topic",
        &[first],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v3\n"),
        ],
    );
    tick(cx, handle);
    let two = format!(
        "The feature branch moved: {} → {} (2 new commits)",
        short(&fixture.topic_tip),
        short(&second)
    );
    settle_until(cx, handle, |window, _| {
        notice(window).as_deref() == Some(two.as_str())
    });
}

#[gpui_kit::test]
fn an_update_in_tip_to_tip_mode_moves_both_sides_and_recomputes_what_it_compares(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        support::choose_reading(window, cx, "proofread-branch-mode/tip-to-tip")
    })
    .expect("tip to tip");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
    });
    let topic = commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    let main = commit_to(
        &fixture,
        "refs/heads/main",
        &[fixture.main_tip],
        &[
            ("shared.txt", "one\ntwo\n"),
            ("base.txt", "base\n"),
            ("target-only.txt", "landed on main\n"),
            ("more.txt", "x\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx)
    })
    .expect("update");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert_eq!(
            label_of(window, "proofread-comparison-target").as_deref(),
            Some(format!("main · {} → topic · {}", short(&main), short(&topic)).as_str()),
            "both sides are the newer tips"
        );
        assert_eq!(
            Some(support::is_chosen(
                window,
                "proofread-branch-mode/tip-to-tip"
            )),
            Some(true),
            "the mode is kept"
        );
        let summary = label_of(window, "proofread-update-summary").unwrap();
        assert!(
            summary.starts_with(&format!(
                "Updated · target {} → {}, feature {} → {}",
                short(&fixture.main_tip),
                short(&main),
                short(&fixture.topic_tip),
                short(&topic)
            )),
            "{summary}"
        );
    })
    .expect("updated");
}

fn sidebar_shown(window: &mut gpui_kit::Window) -> bool {
    window
        .try_find("proofread-sidebar")
        .is_some_and(|sidebar| sidebar.visible() && sidebar.bounds().size.width > gpui_kit::px(1.))
}

fn press_key(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    render_settled(cx, handle);
}

#[gpui_kit::test]
fn opening_a_review_collapses_the_sidebar_and_returning_to_the_repository_shows_it_again(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = open_and_settle(cx, &fixture);
    cx.update_window(handle, |_, window, _| {
        assert!(sidebar_shown(window), "the repository view has its sidebar");
    })
    .expect("the repository view");

    compare(cx, handle, "main", "topic");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !sidebar_shown(window),
            "opening a review collapses the sidebar"
        );
    })
    .expect("the review view");

    press_key(cx, handle, "secondary-b");
    cx.update_window(handle, |_, window, _| assert!(sidebar_shown(window)))
        .expect("shown by Ctrl+B");
    press_key(cx, handle, "secondary-b");
    cx.update_window(handle, |_, window, _| assert!(!sidebar_shown(window)))
        .expect("hidden by Ctrl+B");

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "back to the repository");
    })
    .expect("go back");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none() && sidebar_shown(window)
    });
    press_key(cx, handle, "secondary-b");
    cx.update_window(handle, |_, window, _| assert!(!sidebar_shown(window)))
        .expect("hidden in the repository view");
    press_key(cx, handle, "secondary-b");
    cx.update_window(handle, |_, window, _| assert!(sidebar_shown(window)))
        .expect("shown in the repository view");
}

fn ensure_comparison(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::open_comparison(window, cx);
}

fn close_comparison(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    support::show_files_tab(window, cx);
    support::focus_main_area(window, cx);
}

fn open_comparison(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert!(
            window.try_find("proofread-branch-merge-base").is_some(),
            "the Commits tab says what is compared"
        );
    })
    .expect("open the Commits tab");
}

#[gpui_kit::test]
fn a_branch_review_has_one_header_row_with_its_branches_head_and_commands(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(880.)),
    );
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let header = window.find("proofread-review-header").bounds();
        assert_eq!(
            label_of(window, "proofread-branch-title").as_deref(),
            Some("topic into main"),
            "the title names both branches"
        );
        assert_eq!(
            support::pinned_side(window, "Feature").as_deref(),
            Some(format!("Feature topic · {}", short(&fixture.topic_tip)).as_str()),
            "the pinned head"
        );
        assert_eq!(
            label_of(window, "proofread-finish-review").as_deref(),
            Some("Finish review…")
        );
        for id in ["proofread-diff-view-menu", "proofread-finish-review"] {
            let bounds = window.find(id).bounds();
            assert!(
                bounds.origin.y >= header.origin.y && bounds.bottom() <= header.bottom(),
                "{id} is in the header"
            );
        }
        assert!(
            window.find("proofread-branch-title").bounds().bottom() <= header.top(),
            "the path names the review, above the header"
        );
        let row = window.find("proofread-review-header").bounds();
        for id in [
            "proofread-row-lists",
            "proofread-file-indicator",
            "proofread-finish-review",
        ] {
            let centre = window.find(id).bounds().center();
            assert!(
                centre.y >= row.top() && centre.y <= row.bottom(),
                "at 1400 px {id} (centre {centre:?}) is in {row:?}: one header row"
            );
        }
        assert!(
            window.find("proofread-main-area").bounds().origin.y >= header.bottom(),
            "the header is above the regions"
        );
        assert!(
            window.try_find("proofread-revision-update").is_none(),
            "there is nothing to update to yet, so no command says so"
        );
    })
    .expect("the header");
}

#[gpui_kit::test]
fn the_button_that_finishes_a_review_stays_in_its_place_when_the_panel_opens(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    render_settled(cx, handle);
    support::settle_main_button(cx, handle);
    let before = cx
        .update_window(handle, |_, window, cx| {
            let before = window.find("proofread-finish-review").bounds();
            window.click("proofread-finish-review", cx);
            window.render_frame(cx);
            before
        })
        .expect("open");
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish").is_some(),
            "the panel is open"
        );
        assert!(window.try_find("proofread-finish-review").is_none());
        let done = window.find("proofread-finish-done").bounds();
        assert_eq!(
            (done.top(), done.right()),
            (before.top(), before.right()),
            "with nothing to hand off it is Done, in the same place"
        );
    })
    .expect("the next step");
}

#[gpui_kit::test]
fn a_newer_revision_is_a_chip_in_the_header_and_nothing_else_on_screen_moves(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    render_settled(cx, handle);
    let regions = [
        "proofread-review-header",
        "proofread-list-column",
        "proofread-main-area",
    ];
    let before = cx
        .update_window(handle, |_, window, _| {
            regions.map(|id| window.find(id).bounds())
        })
        .expect("before");

    commit_to(
        &fixture,
        "refs/heads/topic",
        &[fixture.topic_tip],
        &[
            ("shared.txt", "one\nTWO\n"),
            ("base.txt", "base\n"),
            ("feature.txt", "v2\n"),
        ],
    );
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let header = window.find("proofread-review-header").bounds();
        let chip = window.find("proofread-revision-notice").bounds();
        assert!(
            chip.origin.y >= header.origin.y && chip.bottom() <= header.bottom(),
            "the announcement is in the header row"
        );
        let update = window.find("proofread-revision-update");
        assert_ne!(
            update.disabled(),
            Some(true),
            "Update review… is now offered"
        );
        assert!(
            (update.bounds().center().y - chip.center().y)
                .abs()
                .as_f32()
                < 2.,
            "beside the chip"
        );
        let after = regions.map(|id| window.find(id).bounds());
        assert_eq!(
            after, before,
            "the header, the list and the diff did not move"
        );
    })
    .expect("announced");
}

fn state_root() -> TempDir {
    TempDir::new().expect("a temporary state directory")
}

fn open_with_state(cx: &mut TestAppContext, root: &Path) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(
        cx,
        support::Entry::State(
            proofread::ExtensionSources::at(root.join("plugins"), root.join("data")),
            Some(proofread::StateStore::at(root.join("state/workspace.json"))),
        ),
    );
    handle
}

fn commit_row(oid: &git2::Oid) -> String {
    format!(
        "proofread-commit-row/{}",
        proofread_git::commit_comparison_id(&oid.to_string())
    )
}

fn click_commit(cx: &mut TestAppContext, handle: AnyWindowHandle, oid: &git2::Oid, subject: &str) {
    let row = commit_row(oid);
    settle_until(cx, handle, |window, _| {
        window.try_find(row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| window.click(row.clone(), cx))
        .expect("click the commit");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-commit-subject").as_deref() == Some(subject)
    });
}

fn open_review_menu(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        support::open_main_choices(window, cx, "proofread-review-menu");
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .expect("open the Review menu");
}

fn picker_lists_a_started_review(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
    let listed = cx
        .update_window(handle, |_, window, cx| {
            window.click("proofread-review-switch", cx);
            window.render_frame(cx);
            window.elements().iter().any(|element| {
                element.path().last().is_some_and(|id| {
                    matches!(id, gpui_kit::ElementId::Name(name)
                        if name.starts_with("proofread-review-choice/"))
                })
            })
        })
        .expect("open the review picker");
    press_key(cx, handle, "escape");
    listed
}

fn picker_started_rows(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<String> {
    let rows = cx
        .update_window(handle, |_, window, cx| {
            window.click("proofread-review-switch", cx);
            window.render_frame(cx);
            window
                .find_all_by_role(Role::Button)
                .into_iter()
                .filter(|row| {
                    row.path()
                        .last()
                        .is_some_and(|id| format!("{id}").starts_with("proofread-review-choice/"))
                })
                .filter_map(|row| row.label().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .expect("open the review picker");
    press_key(cx, handle, "escape");
    rows
}

#[gpui_kit::test]
fn a_commit_review_with_a_very_long_subject_keeps_the_title_bar_in_one_row(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let subject = format!("fix: {}", "word ".repeat(40).trim_end());
    assert!(subject.chars().count() >= 200);
    let long = {
        let parent = fixture.repository.find_commit(fixture.topic_tip).unwrap();
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520 + 7_200, 60),
        )
        .unwrap();
        fixture
            .repository
            .commit(
                Some("refs/heads/topic"),
                &signature,
                &signature,
                &subject,
                &parent.tree().unwrap(),
                &[&parent],
            )
            .expect("a commit with a long subject")
    };
    let root = state_root();
    let handle = open_with_state(cx, root.path());
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(700.)),
    );
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 2
    });
    open_menu_listing(
        cx,
        handle,
        &long,
        &subject,
        "proofread-review-preset/commit",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx);
    })
    .expect("choose This commit only");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
    });
    let wide_commands = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let band = window.find("proofread-titlebar").bounds();
            let name = window.find("proofread-titlebar-review");
            assert!(name.visible(), "the review's name stays visible");
            let bounds = name.bounds();
            assert!(
                bounds.left() >= band.left() && bounds.right() <= window.viewport_size().width,
                "the name stays inside the window: {bounds:?} in {band:?}"
            );
            assert!(
                bounds.right() <= window.find("proofread-review-switch").bounds().left()
                    && window.find("proofread-review-switch").bounds().right()
                        <= window.find("proofread-commands").bounds().left(),
                "the name gives way to the picker and the commands: {bounds:?}"
            );
            assert!(
                bounds.size.height < band.size.height,
                "the title bar keeps one row: {bounds:?} in {band:?}"
            );
            assert!(
                name.label().is_some_and(|label| label.contains(&subject)),
                "the full subject is still its accessible name"
            );
            window.find("proofread-commands").bounds().size.width
        })
        .expect("the title bar");
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(684.), gpui_kit::px(500.)),
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let commands = window.find("proofread-commands");
        assert_eq!(commands.label(), Some("Commands"));
        assert!(
            commands.bounds().size.width < wide_commands,
            "the shortcut hint gives way at narrow widths"
        );
        assert!(
            window.find("proofread-review-switch").bounds().right() <= commands.bounds().left()
        );
        assert!(window.find("proofread-titlebar-review").visible());
        window.click("proofread-commands", cx);
        assert!(window.find("proofread-picker").visible());
    })
    .expect("the narrow title bar");
}

#[gpui_kit::test]
fn a_commit_reviewed_alone_takes_a_finding_and_reopens_after_a_restart(cx: &mut TestAppContext) {
    let fixture = diverged();
    let root = state_root();
    let handle = open_with_state(cx, root.path());
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 2
    });

    click_commit(cx, handle, &fixture.root, "Open the workspace");
    open_review_menu(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        let item = window.find("proofread-review-preset/commit");
        assert_eq!(item.label(), Some("This commit only"));
        assert_eq!(
            label_of(window, "proofread-review-reason/commit").as_deref(),
            Some("it has no parent to compare with"),
            "the reason is on a second line, not after a colon"
        );
        assert_eq!(
            window.within("popup-menu").find(0usize).disabled(),
            Some(true),
            "unavailable"
        );
        window.click("proofread-review-preset/commit", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-branch-title").is_none());
    })
    .expect("the root commit's menu");
    press_key(cx, handle, "escape");

    click_commit(cx, handle, &fixture.topic_tip, "Propose the feature");
    assert!(
        !picker_lists_a_started_review(cx, handle),
        "clicking commits leaves no review in the picker"
    );

    open_menu_listing(
        cx,
        handle,
        &fixture.topic_tip,
        "Propose the feature",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            label_of(window, "proofread-review-preset/commit").as_deref(),
            Some("This commit only")
        );
        window.click("proofread-review-preset/commit", cx);
    })
    .expect("choose This commit only");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert!(
            label_of(window, "proofread-review-detail")
                .is_some_and(|line| line.contains(&short(&fixture.topic_tip))),
            "the head is the commit, pinned by its full id and shown shortened"
        );
        assert!(
            label_of(window, "proofread-comparison-target")
                .is_some_and(|line| line.contains(&short(&fixture.root))),
            "the base is its first parent"
        );
        assert_eq!(
            label_of(window, "proofread-branch-title"),
            Some("Propose the feature".to_owned()),
            "a commit is named by its subject"
        );
        let detail = label_of(window, "proofread-review-detail").expect("the detail line");
        assert!(
            detail.starts_with(&format!(
                "{} on topic · Ada Lovelace · ",
                short(&fixture.topic_tip)
            )) && detail.ends_with(" ago"),
            "{detail}"
        );
    })
    .expect("the commit's review");

    support::write_finding_on(cx, handle, 2);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Say why the feature is needed", cx);
        window.press("secondary-enter", cx);
    })
    .expect("write a finding");
    settle_until(cx, handle, |window, _| {
        visible_label(window, "Findings · 1")
    });
    cx.run_until_parked();
    assert!(
        picker_lists_a_started_review(cx, handle),
        "the review is listed with the reviews that were started"
    );
    let rows = picker_started_rows(cx, handle);
    assert!(
        rows.iter().any(|row| row.contains(&format!(
            "Propose the feature · Drafting · 1 finding · {} on topic · Ada Lovelace · ",
            short(&fixture.topic_tip)
        ))),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|row| row.starts_with("Propose the feature · Drafting · 1 finding · ")),
        "the row counts the findings not sent, right after its state: {rows:?}"
    );

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-titlebar-repository", cx);
    })
    .expect("go back to the repository by its name");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
    });
    open_menu_listing(
        cx,
        handle,
        &fixture.topic_tip,
        "Propose the feature",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx);
    })
    .expect("choose This commit only again");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some() && visible_label(window, "Findings · 1")
    });

    let mut restarted = cx.new_app();
    let handle = open_with_state(&mut restarted, root.path());
    settle_until(&mut restarted, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-review-detail")
                .is_some_and(|line| line.contains(&short(&fixture.topic_tip)))
            && visible_label(window, "Findings · 1")
    });

    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-titlebar-repository", cx);
        })
        .expect("go back to the repository by its name");
    settle_until(&mut restarted, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
    });
    click_commit(
        &mut restarted,
        handle,
        &fixture.main_tip,
        "Land unrelated work",
    );
    open_menu_settled(
        &mut restarted,
        handle,
        &fixture.main_tip,
        "Land unrelated work",
    );
    restarted
        .update_window(handle, |_, window, cx| {
            window.click("proofread-review-preset/commit", cx);
        })
        .expect("choose This commit only");
    let title = "Land unrelated work".to_owned();
    settle_until(&mut restarted, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some(title.as_str())
    });
    let mut again = restarted.new_app();
    let handle = open_with_state(&mut again, root.path());
    settle_until(&mut again, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some(title.as_str())
    });
}

/// ```text
/// root --- main-tip              (main, checked out)
///      \-- t1 --- t2             (topic)
///      |     \-- o1             (other)
///      \-- x1                   (origin/x, remote-tracking only)
/// ```
struct Branched {
    dir: TempDir,
    repository: git2::Repository,
    root: git2::Oid,
    main_tip: git2::Oid,
    t1: git2::Oid,
    t2: git2::Oid,
    o1: git2::Oid,
    x1: git2::Oid,
    /// The commit `t1` sits on: the root, or groundwork between them.
    g1: git2::Oid,
}

fn branched() -> Branched {
    branched_with(false)
}

/// [`branched`], with `groundwork` a commit of the branches' own between the
/// root and `t1`, so `t1` is not the first commit of the branches.
fn branched_with(groundwork: bool) -> Branched {
    let dir = TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
    let mut when = 1_709_543_520;
    let mut commit = |reference: &str, parent: Option<git2::Oid>, file: &str, subject: &str| {
        when += 600;
        let signature =
            git2::Signature::new("Ada Lovelace", "ada@example.com", &git2::Time::new(when, 0))
                .expect("a signature");
        let mut builder = repository.treebuilder(None).expect("a tree builder");
        let blob = repository.blob(subject.as_bytes()).expect("a blob");
        builder.insert(file, blob, 0o100644).expect("an entry");
        let tree = repository
            .find_tree(builder.write().expect("a tree"))
            .expect("the tree");
        let parent = parent.map(|oid| repository.find_commit(oid).expect("a parent"));
        repository
            .commit(
                Some(reference),
                &signature,
                &signature,
                subject,
                &tree,
                &parent.iter().collect::<Vec<_>>(),
            )
            .expect("a commit")
    };
    let root = commit("refs/heads/main", None, "base.txt", "Open the workspace");
    let g1 = if groundwork {
        commit("refs/heads/topic", Some(root), "g1.txt", "Groundwork")
    } else {
        root
    };
    let t1 = commit("refs/heads/topic", Some(g1), "t1.txt", "Topic one");
    let t2 = commit("refs/heads/topic", Some(t1), "t2.txt", "Topic two");
    let o1 = commit("refs/heads/other", Some(t1), "o1.txt", "Other one");
    let x1 = commit("refs/remotes/origin/x", Some(root), "x1.txt", "Remote only");
    let main_tip = commit("refs/heads/main", Some(root), "m.txt", "Main moves on");
    Branched {
        dir,
        repository,
        root,
        main_tip,
        t1,
        t2,
        o1,
        x1,
        g1,
    }
}

fn open_branched(cx: &mut TestAppContext, fixture: &Branched) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.dir.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 5
    });
    handle
}

fn open_menu_listing(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    oid: &git2::Oid,
    subject: &str,
    expected: &str,
) {
    click_commit(cx, handle, oid, subject);
    for _ in 0..200 {
        open_review_menu(cx, handle);
        let wanted = expected.to_owned();
        let listed = cx
            .update_window(handle, |_, window, _| window.try_find(wanted).is_some())
            .expect("look at the menu");
        if listed {
            return;
        }
        press_key(cx, handle, "escape");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the Review menu never listed {expected}");
}

fn open_menu_settled(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    oid: &git2::Oid,
    subject: &str,
) {
    click_commit(cx, handle, oid, subject);
    for _ in 0..200 {
        open_review_menu(cx, handle);
        let settled = cx
            .update_window(handle, |_, window, _| {
                !visible_label(window, "Looking for this commit\u{2019}s branch…")
            })
            .expect("look at the menu");
        if settled {
            return;
        }
        press_key(cx, handle, "escape");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the Review menu never finished looking for the branches");
}

fn menu_ids(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<String> {
    cx.update_window(handle, |_, window, _| {
        window
            .elements()
            .iter()
            .filter_map(|element| match element.path().last() {
                Some(gpui_kit::ElementId::Name(name))
                    if name.starts_with("proofread-review-preset/") =>
                {
                    Some(name.to_string())
                }
                _ => None,
            })
            .collect()
    })
    .expect("list the menu")
}

fn choose_and_expect(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    item: &str,
    title: &str,
    target: &str,
    feature: &str,
) {
    let item = item.to_owned();
    cx.update_window(handle, |_, window, cx| window.click(item, cx))
        .expect("choose the item");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some(title)
    });
    cx.update_window(handle, |_, window, _| {
        match support::pinned_side(window, "Feature") {
            Some(label) => {
                assert_eq!(label, feature);
                assert_eq!(
                    support::pinned_side(window, "Target").as_deref(),
                    Some(target)
                );
            }
            // A review pinned by id has no sides to read in the header: its
            // line names the commit.
            None => {
                let id = feature.rsplit(" · ").next().unwrap_or_default();
                assert!(
                    [
                        label_of(window, "proofread-review-detail"),
                        label_of(window, "proofread-branch-title"),
                    ]
                    .iter()
                    .flatten()
                    .any(|line| line.contains(id)),
                    "{feature}"
                );
            }
        }
    })
    .expect("the review's sides");
}

fn back_to_repository(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-titlebar-repository", cx);
    })
    .expect("go back to the repository by its name");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_none()
    });
}

#[gpui_kit::test]
fn each_branch_preset_opens_its_base_and_head_pinned_as_the_menu_says(cx: &mut TestAppContext) {
    let fixture = branched();
    // `topic` gets a third commit, so `t2` is in the middle of it: the
    // partial ranges are different diffs from the commit and the branch.
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let handle = open_branched(cx, &fixture);

    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/up-to-here",
    );
    assert_eq!(
        menu_ids(cx, handle),
        [
            "proofread-review-preset/branch",
            "proofread-review-preset/to-tip",
            "proofread-review-preset/up-to-here",
            "proofread-review-preset/commit",
        ],
        "one branch, so no section names a branch"
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/to-tip",
        &format!("topic from {}", short(&fixture.t1)),
        &format!("Target {} · {}", short(&fixture.t1), short(&fixture.t1)),
        &format!("Feature topic · {}", short(&t3)),
    );
    back_to_repository(cx, handle);

    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/up-to-here",
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/up-to-here",
        &format!("topic up to {}", short(&fixture.t2)),
        &format!("Target {} · {}", short(&fixture.root), short(&fixture.root)),
        &format!("Feature {} · {}", short(&fixture.t2), short(&fixture.t2)),
    );
    back_to_repository(cx, handle);

    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/up-to-here",
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/branch",
        "topic into main",
        &format!("Target main · {}", short(&fixture.main_tip)),
        &format!("Feature topic · {}", short(&t3)),
    );
}

#[gpui_kit::test]
fn a_commit_at_the_tip_of_the_default_branch_gets_only_the_commit(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    open_menu_settled(cx, handle, &fixture.main_tip, "Main moves on");
    assert_eq!(
        menu_ids(cx, handle),
        ["proofread-review-preset/commit"],
        "on the default branch's tip, there is only the commit"
    );
}

#[gpui_kit::test]
fn a_commit_only_a_remote_tracking_branch_holds_uses_that_branch(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    open_menu_listing(
        cx,
        handle,
        &fixture.x1,
        "Remote only",
        "proofread-review-preset/branch",
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/branch",
        "origin/x into main",
        &format!("Target main · {}", short(&fixture.main_tip)),
        &format!("Feature origin/x · {}", short(&fixture.x1)),
    );
}

#[gpui_kit::test]
fn a_commit_on_two_branches_gets_a_section_for_each(cx: &mut TestAppContext) {
    let fixture = branched_with(true);
    let handle = open_branched(cx, &fixture);
    open_menu_listing(
        cx,
        handle,
        &fixture.t1,
        "Topic one",
        "proofread-review-preset/to-tip/topic",
    );
    let ids = menu_ids(cx, handle);
    for branch in ["topic", "other"] {
        for kind in ["to-tip", "up-to-here", "branch"] {
            let id = format!("proofread-review-preset/{kind}/{branch}");
            assert!(ids.contains(&id), "{id} in {ids:?}");
        }
    }
    assert!(ids.contains(&"proofread-review-preset/commit".to_owned()));
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/to-tip/other",
        &format!("other from {}", short(&fixture.g1)),
        &format!("Target {} · {}", short(&fixture.g1), short(&fixture.g1)),
        &format!("Feature other · {}", short(&fixture.o1)),
    );
}

#[gpui_kit::test]
fn the_branch_last_revealed_names_the_menu_of_a_commit_clicked_after(cx: &mut TestAppContext) {
    let fixture = branched_with(true);
    let handle = open_branched(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-sidebar-ref/refs/heads/other", cx);
    })
    .expect("reveal other");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-commit-subject").as_deref() == Some("Other one")
    });
    open_menu_listing(
        cx,
        handle,
        &fixture.t1,
        "Topic one",
        "proofread-review-preset/to-tip",
    );
    let ids = menu_ids(cx, handle);
    assert!(
        !ids.iter()
            .any(|id| id.ends_with("/topic") || id.ends_with("/other")),
        "one section, for the branch revealed: {ids:?}"
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/to-tip",
        &format!("other from {}", short(&fixture.g1)),
        &format!("Target {} · {}", short(&fixture.g1), short(&fixture.g1)),
        &format!("Feature other · {}", short(&fixture.o1)),
    );
}

#[gpui_kit::test]
fn updating_a_from_here_review_moves_only_its_head(cx: &mut TestAppContext) {
    let fixture = branched();
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/to-tip",
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/to-tip",
        &format!("topic from {}", short(&fixture.t1)),
        &format!("Target {} · {}", short(&fixture.t1), short(&fixture.t1)),
        &format!("Feature topic · {}", short(&t3)),
    );
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    tick(cx, handle);
    settle_until(cx, handle, |window, _| notice(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-revision-update", cx);
    })
    .expect("update the review");
    settle_until(cx, handle, |window, _| {
        notice(window).is_none()
            && support::pinned_side(window, "Feature")
                .is_some_and(|label| label == format!("Feature topic · {}", short(&t4)))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            support::pinned_side(window, "Target").as_deref(),
            Some(format!("Target {} · {}", short(&fixture.t1), short(&fixture.t1)).as_str()),
            "the base is a commit and stays"
        );
        assert_eq!(
            label_of(window, "proofread-branch-title").as_deref(),
            Some(format!("topic from {}", short(&fixture.t1)).as_str()),
            "the title keeps its base and its branch"
        );
    })
    .expect("the base stayed");
    cx.run_until_parked();

    let mut restarted = cx.new_app();
    let handle = open_with_state(&mut restarted, root.path());
    settle_until(&mut restarted, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref()
            == Some(format!("topic from {}", short(&fixture.t1)).as_str())
            && support::pinned_side(window, "Feature").as_deref()
                == Some(format!("Feature topic · {}", short(&t4)).as_str())
    });
    let _ = (fixture.root, fixture.main_tip);
}

/// Open a menu with `open` until it lists `expected`: the branches that hold
/// the commit are read in the background, and a menu opened before they are in
/// is built without them.
fn open_until_listing(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    expected: &str,
    open: impl Fn(&mut gpui_kit::Window, &mut gpui_kit::App),
) {
    for _ in 0..200 {
        cx.update_window(handle, |_, window, cx| {
            open(window, cx);
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .expect("open the menu");
        let wanted = expected.to_owned();
        let listed = cx
            .update_window(handle, |_, window, _| window.try_find(wanted).is_some())
            .expect("look at the menu");
        if listed {
            return;
        }
        press_key(cx, handle, "escape");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the menu never listed {expected}");
}

#[gpui_kit::test]
fn a_right_click_on_a_commit_row_offers_that_commits_reviews(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_branched_diverged(cx, &fixture);
    click_commit(cx, handle, &fixture.main_tip, "Land unrelated work");
    let row = commit_row(&fixture.topic_tip);
    open_until_listing(
        cx,
        handle,
        "proofread-review-preset/branch",
        |window, cx| window.right_click(row.clone(), cx),
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-preset/commit").as_deref(),
            Some("This commit only")
        );
    })
    .expect("the row's menu");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx)
    })
    .expect("choose This commit only");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title") == Some("Propose the feature".to_owned())
    });
}

#[gpui_kit::test]
fn the_keyboard_opens_the_selected_commits_menu(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_branched_diverged(cx, &fixture);
    click_commit(cx, handle, &fixture.topic_tip, "Propose the feature");
    for key in ["enter", "shift-f10", "menu"] {
        open_until_listing(
            cx,
            handle,
            "proofread-review-preset/branch",
            |window, cx| window.press(key, cx),
        );
        press_key(cx, handle, "escape");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-review-preset/branch").is_none(),
                "{key}: Esc closes the menu"
            );
        })
        .expect("the menu is closed");
    }
    cx.update_window(handle, |_, window, cx| window.press("down", cx))
        .expect("move the selection");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-commit-subject")
            .is_some_and(|subject| subject != "Propose the feature")
    });
}

#[gpui_kit::test]
fn the_palette_opens_the_selected_commits_menu_and_says_when_none_is(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        let label =
            support::command_label(window, cx, "review the selected", "review-selected-commit")
                .expect("the palette lists the command");
        assert!(
            label.contains("Select a commit in the history first."),
            "{label}"
        );
    })
    .expect("the command without a commit");

    let fixture = diverged();
    let handle = open_branched_diverged(cx, &fixture);
    click_commit(cx, handle, &fixture.topic_tip, "Propose the feature");
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "review the selected")
    })
    .expect("run the command");
    open_until_listing(cx, handle, "proofread-review-preset/branch", |_, _| {});

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx)
    })
    .expect("review the commit alone");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let label =
            support::command_label(window, cx, "review the selected", "review-selected-commit")
                .expect("the palette lists the command");
        assert!(
            label.contains("The repository's history is not on screen."),
            "{label}"
        );
    })
    .expect("the command in a review");
}

fn open_branched_diverged(cx: &mut TestAppContext, fixture: &Diverged) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.dir.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 2
    });
    handle
}

fn push_commit(
    fixture: &Branched,
    reference: &str,
    parent: git2::Oid,
    file: &str,
    subject: &str,
) -> git2::Oid {
    let repository = &fixture.repository;
    let signature = git2::Signature::new(
        "Grace",
        "grace@example.com",
        &git2::Time::new(1_709_570_000, 0),
    )
    .expect("a signature");
    let parent = repository.find_commit(parent).expect("a parent");
    let mut builder = repository
        .treebuilder(Some(&parent.tree().expect("its tree")))
        .expect("a tree builder");
    let blob = repository.blob(subject.as_bytes()).expect("a blob");
    builder.insert(file, blob, 0o100644).expect("an entry");
    let tree = repository
        .find_tree(builder.write().expect("a tree"))
        .expect("the tree");
    let id = repository
        .commit(None, &signature, &signature, subject, &tree, &[&parent])
        .expect("a commit");
    repository
        .reference(reference, id, true, "pushed")
        .expect("move the ref");
    id
}

fn push_without(
    fixture: &Branched,
    reference: &str,
    parent: git2::Oid,
    file: &str,
    subject: &str,
) -> git2::Oid {
    let repository = &fixture.repository;
    let signature = git2::Signature::new(
        "Grace",
        "grace@example.com",
        &git2::Time::new(1_709_570_000, 0),
    )
    .expect("a signature");
    let parent = repository.find_commit(parent).expect("a parent");
    let parent_tree = parent.tree().expect("its tree");
    let mut builder = repository.treebuilder(None).expect("a tree builder");
    for entry in parent_tree.iter() {
        let name = entry.name().expect("a name");
        if name == file {
            continue;
        }
        builder
            .insert(name, entry.id(), entry.filemode())
            .expect("an entry");
    }
    let tree = repository
        .find_tree(builder.write().expect("a tree"))
        .expect("the tree");
    let id = repository
        .commit(None, &signature, &signature, subject, &tree, &[&parent])
        .expect("a commit");
    repository
        .reference(reference, id, true, "pushed")
        .expect("move the ref");
    id
}

fn open_branched_with_state(
    cx: &mut TestAppContext,
    fixture: &Branched,
    root: &Path,
) -> AnyWindowHandle {
    let handle = open_with_state(cx, root);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.dir.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 5
    });
    handle
}

fn review_topic_from_menu(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    fixture: &Branched,
    with_finding: bool,
) {
    review_topic_writing(cx, handle, fixture, with_finding.then_some(2));
}

/// [`review_topic_from_menu`], writing the finding from entry `finding` of the
/// Finding button: 0 on the selected line, 2 on the whole change.
fn review_topic_writing(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    fixture: &Branched,
    finding: Option<usize>,
) {
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/branch", cx);
    })
    .expect("choose the whole branch");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some("topic into main")
            && label_of(window, "proofread-file-indicator").is_some()
    });
    if let Some(entry) = finding {
        support::write_finding_on(cx, handle, entry);
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input("Say why the feature is needed", cx);
            window.press("secondary-enter", cx);
        })
        .expect("write a finding");
        settle_until(cx, handle, |window, _| {
            visible_label(window, "Findings · 1")
        });
        cx.run_until_parked();
    }
    back_to_repository(cx, handle);
}

fn restart_on_repository(
    cx: &mut TestAppContext,
    root: &Path,
    oid: &git2::Oid,
) -> (TestAppContext, AnyWindowHandle) {
    let mut again = cx.new_app();
    let handle = open_with_state(&mut again, root);
    let row = commit_row(oid);
    settle_until(&mut again, handle, |window, _| {
        window.try_find(row.clone()).is_some()
    });
    (again, handle)
}

fn scope_on(window: &gpui_kit::Window) -> Option<(bool, String)> {
    let new = window.try_find("proofread-review-scope/new")?;
    Some((new.checked() == Some(true), new.label()?.to_owned()))
}

#[gpui_kit::test]
fn a_scoped_update_names_a_marked_file_that_left_the_review(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/branch", cx);
    })
    .expect("choose the whole branch");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some("topic into main")
            && window.try_find("proofread-file-reviewed/t2.txt").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-file-reviewed/t2.txt", cx);
        window.render_frame(cx);
    })
    .expect("mark t2.txt reviewed");
    cx.run_until_parked();
    back_to_repository(cx, handle);

    let t3 = push_without(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t2.txt",
        "Drop two",
    );
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t3);
    let cx = &mut restarted;
    open_menu_listing(cx, handle, &t3, "Drop two", "proofread-review-preset/since");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/since", cx);
    })
    .expect("choose New since your last review");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-update-summary").is_some()
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            scope_on(window).map(|(on, _)| on),
            Some(true),
            "the update ran as New since, and stayed scoped"
        );
        let text = label_of(window, "proofread-update-summary").expect("the update summary");
        assert!(
            text.contains("1 file you had reviewed is no longer in the review"),
            "the mark that left the review is counted while scoped: {text}"
        );
    })
    .expect("the departed mark is counted");
}

#[gpui_kit::test]
fn new_since_scopes_the_branch_review_and_keeps_its_finding(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_writing(cx, handle, &fixture, Some(0));
    let drafts = draft_files(root.path());
    assert_eq!(drafts.len(), 1, "the branch review's draft: {drafts:?}");
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t4);
    let cx = &mut restarted;

    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/since",
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-preset/since").as_deref(),
            Some("New since your last review")
        );
        assert_eq!(count_of(window, "since").as_deref(), Some("2 commits"));
    })
    .expect("the item");
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/since",
        "topic into main",
        &format!("Target main · {}", short(&fixture.main_tip)),
        &format!("Feature topic · {}", short(&t4)),
    );
    settle_until(cx, handle, |window, _| {
        scope_on(window).is_some_and(|(on, _)| on)
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            scope_on(window),
            Some((true, "New since your last read (2 commits)".to_owned()))
        );
        assert_eq!(
            window.find("proofread-review-scope/all").checked(),
            Some(false)
        );
        assert!(
            list_names(window, "t3.txt") && list_names(window, "t4.txt"),
            "the two new commits' files"
        );
        assert!(!list_names(window, "t2.txt"), "and nothing reviewed before");
        assert!(
            visible_label(window, "Findings · 1"),
            "the branch review's own draft, with its finding"
        );
    })
    .expect("the scoped review");
    open_comparison(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        ensure_comparison(window, cx);
        assert_eq!(
            label_of(window, "proofread-branch-merge-base").as_deref(),
            Some(format!("Merge base {}", short(&fixture.root)).as_str()),
            "the review's merge base, not the head that was last read"
        );
    })
    .expect("the comparison");
    let rows = picker_started_rows(cx, handle);
    assert_eq!(
        rows.iter().filter(|row| row.contains("topic")).count(),
        1,
        "one review of the branch: {rows:?}"
    );

    assert_eq!(
        draft_files(root.path()),
        drafts,
        "the same draft, and no other"
    );
    cx.update_window(handle, |_, window, _| {
        let summary = label_of(window, "proofread-update-summary").unwrap_or_default();
        assert!(
            summary.starts_with(&format!(
                "Updated · feature {} → {}",
                short(&fixture.t2),
                short(&t4)
            )),
            "the update's record: {summary:?}"
        );
    })
    .expect("the update's record");
    cx.run_until_parked();
    let saved = saved_review(root.path());
    assert!(!saved["update"].is_null(), "the update is saved: {saved}");

    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .expect("open the Findings tab");
    render_settled(cx, handle);
    let row = cx
        .update_window(handle, |_, window, _| {
            let rows = support::finding_rows(window);
            assert_eq!(rows.len(), 1, "the finding is listed: {rows:?}");
            rows[0].0.clone()
        })
        .expect("the Findings tab");
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-finding-row/{row}"), cx);
    })
    .expect("choose the finding");
    settle_until(cx, handle, |window, _| {
        window.find("proofread-review-scope/all").checked() == Some(true)
            && label_of(window, "proofread-file-indicator").is_some_and(|at| at.ends_with(" of 4"))
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !visible_label(window, "nothing to scroll to"),
            "the finding is reachable"
        );
    })
    .expect("the finding's place");
}

/// `topic` with four commits: `t1`, `t2`, one that changes `t2.txt` again, and
/// one that adds `t4.txt`. Its review is open on the Commits tab.
fn four_commits(
    cx: &mut TestAppContext,
    root: &Path,
) -> (Branched, [git2::Oid; 2], AnyWindowHandle) {
    let fixture = branched();
    let topic = "refs/heads/topic";
    let t3 = push_commit(&fixture, topic, fixture.t2, "t2.txt", "Topic three");
    let t4 = push_commit(&fixture, topic, t3, "t4.txt", "Topic four");
    let handle = open_branched_with_state(cx, &fixture, root);
    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/branch", cx);
    })
    .expect("choose the whole branch");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some("topic into main")
            && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, cx| support::show_commits(window, cx))
        .expect("open the Commits tab");
    render_settled(cx, handle);
    (fixture, [t3, t4], handle)
}

fn part_shown(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-review-scope/commits")
}

fn settle_on_part(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    part: Option<&str>,
    files: &str,
) {
    settle_until(cx, handle, |window, _| {
        part_shown(window).as_deref() == part
            && label_of(window, "proofread-file-indicator").as_deref() == Some(files)
    });
    render_settled(cx, handle);
}

fn choose_commit(cx: &mut TestAppContext, handle: AnyWindowHandle, oid: &git2::Oid) {
    let row = commit_row(oid);
    cx.update_window(handle, |_, window, cx| window.click(row, cx))
        .expect("choose the commit");
}

#[gpui_kit::test]
fn a_commit_of_the_commits_tab_narrows_the_review_and_all_changes_widens_it(
    cx: &mut TestAppContext,
) {
    let root = state_root();
    let (fixture, [t3, t4], handle) = four_commits(cx, root.path());
    let selected = |window: &gpui_kit::Window, row: String| window.find(row).selected();
    cx.update_window(handle, |_, window, _| {
        assert_eq!(part_shown(window), None);
        assert_eq!(
            selected(window, "proofread-every-commit-row".to_owned()),
            Some(true),
            "the whole review is what the list has selected"
        );
    })
    .expect("the whole review");

    choose_commit(cx, handle, &t3);
    settle_on_part(cx, handle, Some("Commit 3 of 4"), "File 1 of 1");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-branch-title").as_deref(),
            Some("topic into main"),
            "it is the same review"
        );
        assert_eq!(selected(window, commit_row(&t3)), Some(true));
        assert_eq!(selected(window, commit_row(&t4)), Some(false));
        assert!(
            visible_label(window, "Commits · 4"),
            "the list keeps every commit of the review"
        );
    })
    .expect("one commit");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-scope/newer", cx);
    })
    .expect("step to the newer commit");
    settle_on_part(cx, handle, Some("Commit 4 of 4"), "File 1 of 1");
    press_key(cx, handle, "shift-down");
    settle_on_part(cx, handle, Some("2 commits"), "File 1 of 2");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(selected(window, commit_row(&t3)), Some(true));
        assert_eq!(selected(window, commit_row(&t4)), Some(true));
        assert_eq!(selected(window, commit_row(&fixture.t2)), Some(false));
    })
    .expect("two commits");

    press_key(cx, handle, "escape");
    settle_until(cx, handle, |window, _| {
        part_shown(window).is_none() && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            selected(window, "proofread-every-commit-row".to_owned()),
            Some(true)
        );
        assert!(
            window.try_find("proofread-review-scope/all").is_none(),
            "nothing to choose between is left over the diff"
        );
    })
    .expect("the whole review again");
}

#[gpui_kit::test]
fn a_review_narrowed_to_a_commit_reopens_narrowed_after_a_restart(cx: &mut TestAppContext) {
    let root = state_root();
    let (_fixture, [t3, _], handle) = four_commits(cx, root.path());
    choose_commit(cx, handle, &t3);
    settle_on_part(cx, handle, Some("Commit 3 of 4"), "File 1 of 1");
    cx.run_until_parked();

    let mut again = cx.new_app();
    let handle = open_with_state(&mut again, root.path());
    settle_on_part(&mut again, handle, Some("Commit 3 of 4"), "File 1 of 1");
    again
        .update_window(handle, |_, window, _| {
            assert!(visible_label(window, "Commits · 4"));
        })
        .expect("the commits of the whole review");
}

#[gpui_kit::test]
fn an_update_keeps_the_commit_shown_while_the_review_still_has_it(cx: &mut TestAppContext) {
    let root = state_root();
    let (fixture, [t3, t4], handle) = four_commits(cx, root.path());
    let topic = "refs/heads/topic";
    let update = |cx: &mut TestAppContext| {
        support::refocus(cx, handle);
        settle_until(cx, handle, |window, _| {
            window.try_find("proofread-revision-update").is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            window.click("proofread-revision-update", cx);
        })
        .expect("update the review");
    };
    choose_commit(cx, handle, &t3);
    settle_on_part(cx, handle, Some("Commit 3 of 4"), "File 1 of 1");

    push_commit(&fixture, topic, t4, "t5.txt", "Topic five");
    update(cx);
    settle_on_part(cx, handle, Some("Commit 3 of 5"), "File 1 of 1");

    push_commit(
        &fixture,
        topic,
        fixture.t2,
        "t3.txt",
        "Topic three, rewritten",
    );
    update(cx);
    settle_until(cx, handle, |window, _| {
        visible_label(window, "Commits · 3")
            && part_shown(window).is_none()
            && label_of(window, "proofread-file-indicator").is_some()
    });
}

#[gpui_kit::test]
fn a_mark_on_a_commit_counts_for_the_review_where_no_other_commit_changes_the_file(
    cx: &mut TestAppContext,
) {
    let root = state_root();
    let (_fixture, [t3, t4], handle) = four_commits(cx, root.path());
    let mark = |cx: &mut TestAppContext, path: &str| {
        let control = format!("proofread-file-reviewed/{path}");
        cx.update_window(handle, |_, window, cx| {
            window.click(control, cx);
            window.render_frame(cx);
        })
        .expect("mark the file");
        cx.run_until_parked();
    };
    let marked = |cx: &mut TestAppContext, path: &str| {
        let control = format!("proofread-file-reviewed/{path}");
        cx.update_window(handle, |_, window, _| window.find(control).checked())
            .expect("the file's control")
    };
    choose_commit(cx, handle, &t4);
    settle_on_part(cx, handle, Some("Commit 4 of 4"), "File 1 of 1");
    mark(cx, "t4.txt");
    choose_commit(cx, handle, &t3);
    settle_on_part(cx, handle, Some("Commit 3 of 4"), "File 1 of 1");
    mark(cx, "t2.txt");

    press_key(cx, handle, "escape");
    settle_until(cx, handle, |window, _| {
        part_shown(window).is_none()
            && window.try_find("proofread-file-reviewed/t4.txt").is_some()
            && window.try_find("proofread-file-reviewed/t2.txt").is_some()
    });
    render_settled(cx, handle);
    assert_eq!(marked(cx, "t4.txt"), Some(true), "only that commit adds it");
    assert_eq!(
        marked(cx, "t2.txt"),
        Some(false),
        "an earlier commit changes it too, and was not read"
    );

    mark(cx, "t4.txt");
    choose_commit(cx, handle, &t4);
    settle_on_part(cx, handle, Some("Commit 4 of 4"), "File 1 of 1");
    choose_commit(cx, handle, &t3);
    settle_on_part(cx, handle, Some("Commit 3 of 4"), "File 1 of 1");
    assert_eq!(marked(cx, "t2.txt"), Some(true), "the commit keeps its own");
}

#[gpui_kit::test]
fn a_finding_on_a_line_that_only_its_commit_has_leads_back_to_its_commit(cx: &mut TestAppContext) {
    let root = state_root();
    let (fixture, _, handle) = four_commits(cx, root.path());
    choose_commit(cx, handle, &fixture.t2);
    settle_until(cx, handle, |window, _| {
        part_shown(window).as_deref() == Some("Commit 2 of 4")
            && window.try_find("proofread-file-reviewed/t2.txt").is_some()
    });
    support::write_finding_on(cx, handle, 0);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Why two?", cx);
    })
    .expect("write");
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-scope/newer", cx);
        window.render_frame(cx);
        assert!(
            label_of(window, "proofread-review-scope-note")
                .is_some_and(|note| note.starts_with("Close the finding you are writing")),
            "the line being written on stays on screen"
        );
        window.press("secondary-enter", cx);
    })
    .expect("save the finding");
    settle_until(cx, handle, |window, _| {
        visible_label(window, "Findings · 1")
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-scope/all", cx);
    })
    .expect("all changes");
    settle_until(cx, handle, |window, _| {
        part_shown(window).is_none() && label_of(window, "proofread-file-indicator").is_some()
    });
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .expect("open the Findings tab");
    render_settled(cx, handle);
    let row = cx
        .update_window(handle, |_, window, _| {
            let rows = support::finding_rows(window);
            assert_eq!(rows.len(), 1, "{rows:?}");
            assert!(rows[0].1.contains("in this review"), "{rows:?}");
            rows[0].0.clone()
        })
        .expect("the finding");
    cx.update_window(handle, |_, window, cx| {
        window.click(format!("proofread-finding-row/{row}"), cx);
    })
    .expect("choose the finding");
    settle_until(cx, handle, |window, _| {
        part_shown(window).as_deref() == Some("Commit 2 of 4")
            && label_of(window, "proofread-file-indicator").is_some()
    });
}

#[gpui_kit::test]
fn a_handoff_made_while_the_scope_is_on_states_the_reviews_own_revisions_and_its_range(
    cx: &mut TestAppContext,
) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_writing(cx, handle, &fixture, Some(0));
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    let mut restarted = cx.new_app();
    restarted.update(proofread::init);
    let (handle, _view) = support::open_app(
        &mut restarted,
        support::Entry::State(
            proofread::ExtensionSources::at(root.path().join("plugins"), root.path().join("data"))
                .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")),
            Some(proofread::StateStore::at(
                root.path().join("state/workspace.json"),
            )),
        ),
    );
    let cx = &mut restarted;
    let row = commit_row(&t4);
    settle_until(cx, handle, |window, _| {
        window.try_find(row.clone()).is_some()
    });
    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/since",
    );
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/since",
        "topic into main",
        &format!("Target main · {}", short(&fixture.main_tip)),
        &format!("Feature topic · {}", short(&t4)),
    );
    settle_until(cx, handle, |window, _| {
        scope_on(window).is_some_and(|(on, _)| on)
    });
    support::run_command_via(cx, handle, "Agent handoff…");
    let preview = |window: &gpui_kit::Window| {
        window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Handoff preview"))
            .and_then(|input| input.value().map(str::to_owned))
            .unwrap_or_default()
    };
    let mut text = String::new();
    settle_until(cx, handle, |window, _| {
        text = preview(window);
        text.contains("Base:")
    });
    for wanted in [
        format!("`{}`", fixture.main_tip),
        format!("`{}`", t4),
        format!("since `{}`", short(&fixture.t2)),
    ] {
        assert!(
            text.contains(&wanted),
            "the handoff holds {wanted}:\n{text}"
        );
    }
}

fn count_of(window: &gpui_kit::Window, kind: &str) -> Option<String> {
    window
        .try_find(format!("proofread-review-count/{kind}"))
        .and_then(|element| element.label().map(str::to_owned))
}

#[gpui_kit::test]
fn a_tip_menu_offers_each_diff_once_and_every_item_has_a_count(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/branch",
    );
    assert_eq!(
        menu_ids(cx, handle),
        [
            "proofread-review-preset/branch",
            "proofread-review-preset/commit"
        ],
        "to the tip and up to here are the same diffs as these two, on the tip"
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(count_of(window, "branch").as_deref(), Some("2 commits"));
        assert_eq!(count_of(window, "commit").as_deref(), Some("1 commit"));
        assert_eq!(
            label_of(window, "proofread-review-preset/commit").as_deref(),
            Some("This commit only")
        );
        assert_eq!(
            label_of(window, "proofread-review-preset/branch").as_deref(),
            Some("Whole branch into main")
        );
    })
    .expect("the menu's items");
}

#[gpui_kit::test]
fn a_middle_commit_counts_the_commits_to_the_tip_and_up_to_here(cx: &mut TestAppContext) {
    let fixture = branched();
    push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let handle = open_branched(cx, &fixture);
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/to-tip",
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(count_of(window, "to-tip").as_deref(), Some("2 commits"));
        assert_eq!(count_of(window, "up-to-here").as_deref(), Some("2 commits"));
        assert_eq!(count_of(window, "branch").as_deref(), Some("3 commits"));
    })
    .expect("the menu's counts");
}

#[gpui_kit::test]
fn the_first_commit_of_a_branch_does_not_repeat_the_diffs_it_offers(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    open_menu_listing(
        cx,
        handle,
        &fixture.t1,
        "Topic one",
        "proofread-review-preset/branch/topic",
    );
    let mut ids = menu_ids(cx, handle);
    ids.sort();
    assert_eq!(
        ids,
        [
            "proofread-review-preset/branch/other",
            "proofread-review-preset/branch/topic",
            "proofread-review-preset/commit"
        ],
        "the whole branch, once each, and the commit alone"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(visible_label(window, "topic"), "a heading for each branch");
        assert!(visible_label(window, "other"), "a heading for each branch");
    })
    .expect("the menu's headings");
}

#[gpui_kit::test]
fn a_menu_opened_by_a_right_click_highlights_its_first_item(cx: &mut TestAppContext) {
    let fixture = diverged();
    let handle = open_branched_diverged(cx, &fixture);
    click_commit(cx, handle, &fixture.main_tip, "Land unrelated work");
    let row = commit_row(&fixture.topic_tip);
    open_until_listing(
        cx,
        handle,
        "proofread-review-preset/branch",
        |window, cx| window.right_click(row.clone(), cx),
    );
    render_settled(cx, handle);
    render_settled(cx, handle);
    let first = menu_ids(cx, handle).first().cloned();
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            support::highlighted_menu_row(window),
            first,
            "the first item is highlighted, not the one under the pointer"
        );
    })
    .expect("the open menu");
}

#[gpui_kit::test]
fn after_new_commits_new_since_is_first_and_enter_chooses_it(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_writing(cx, handle, &fixture, Some(0));
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t4);
    let cx = &mut restarted;
    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/since",
    );
    assert_eq!(
        menu_ids(cx, handle).first().map(String::as_str),
        Some("proofread-review-preset/since"),
        "New since is first: {:?}",
        menu_ids(cx, handle)
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-preset/since").as_deref(),
            Some("New since your last review")
        );
        assert_eq!(count_of(window, "since").as_deref(), Some("2 commits"));
        assert_eq!(
            label_of(window, "proofread-review-preset/branch").as_deref(),
            Some("Open \u{201c}topic into main\u{201d}")
        );
        assert!(
            count_of(window, "branch").is_some_and(|state| state.contains("1 finding")),
            "the existing review's state: {:?}",
            count_of(window, "branch")
        );
    })
    .expect("the menu's items");
    press_key(cx, handle, "escape");
    let rows = picker_started_rows(cx, handle);
    assert!(
        rows.iter()
            .any(|row| row.contains("topic") && row.contains("2 new commits")),
        "{rows:?}"
    );
    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/since",
    );
    press_key(cx, handle, "enter");
    settle_until(cx, handle, |window, _| {
        scope_on(window).is_some_and(|(on, _)| on)
    });
}

fn draft_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, files);
            } else {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&root.join("state/drafts"), &mut files);
    files.sort();
    files
}

fn saved_review(root: &Path) -> serde_json::Value {
    let bytes = std::fs::read(root.join("state/workspace.json")).expect("the workspace file");
    let mut document: serde_json::Value =
        serde_json::from_slice(&bytes).expect("the workspace file is JSON");
    document["review"].take()
}

#[gpui_kit::test]
fn highlighting_new_since_tints_the_new_commits(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_writing(cx, handle, &fixture, Some(0));
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t4);
    let cx = &mut restarted;
    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/since",
    );
    let commits = [fixture.t1, fixture.t2, t3];
    cx.update_window(handle, |_, window, cx| {
        window.hover("proofread-review-preset/since", cx);
        window.render_frame(cx);
    })
    .expect("highlight New since");
    cx.run_until_parked();
    let filled = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            commits
                .iter()
                .copied()
                .filter(|oid| {
                    let bounds = window.find(commit_row(oid)).bounds();
                    support::painted::own_fill_of(window, bounds, 1.).is_some()
                })
                .collect::<Vec<_>>()
        })
        .expect("the rows' fills");
    assert_eq!(filled, [t3], "only the commits after the last review");
}

#[gpui_kit::test]
fn an_amended_branch_reads_as_rewritten_and_is_compared_tip_to_tip(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_from_menu(cx, handle, &fixture, true);
    let amended = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t1,
        "t2b.txt",
        "Topic two, again",
    );
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &amended);
    let cx = &mut restarted;

    open_menu_listing(
        cx,
        handle,
        &amended,
        "Topic two, again",
        "proofread-review-preset/since",
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-preset/since").as_deref(),
            Some("Changes since your last review")
        );
        assert_eq!(
            label_of(window, "proofread-review-reason/since").as_deref(),
            Some("The branch was rewritten")
        );
    })
    .expect("the item");
    choose_and_expect(
        cx,
        handle,
        "proofread-review-preset/since",
        "topic into main",
        &format!("Target main · {}", short(&fixture.main_tip)),
        &format!("Feature topic · {}", short(&amended)),
    );
    settle_until(cx, handle, |window, _| {
        scope_on(window).is_some_and(|(on, _)| on)
            && label_of(window, "proofread-file-indicator").is_some()
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            scope_on(window),
            Some((
                true,
                "New since your last read (branch was rewritten)".to_owned()
            ))
        );
        assert!(list_names(window, "t2.txt") && list_names(window, "t2b.txt"));
    })
    .expect("compared tip to tip");
}

#[gpui_kit::test]
fn nothing_new_leaves_the_item_unavailable_and_says_why(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_from_menu(cx, handle, &fixture, true);

    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/since",
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-preset/since").as_deref(),
            Some("New since your last review")
        );
        let reason = label_of(window, "proofread-review-reason/since").expect("its reason");
        assert!(
            reason.starts_with("Nothing new since your review on "),
            "{reason}"
        );
        let disabled = (0..8usize).any(|index| {
            let item = window.within("popup-menu").find(index);
            item.label()
                .is_some_and(|label| label.starts_with("New since"))
                && item.disabled() == Some(true)
        });
        assert!(disabled, "the item is unavailable");
    })
    .expect("the item");
}

#[gpui_kit::test]
fn a_review_without_work_does_not_count_as_your_last_review(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_from_menu(cx, handle, &fixture, true);
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t3);
    let cx = &mut restarted;
    open_menu_listing(
        cx,
        handle,
        &t3,
        "Topic three",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx);
    })
    .expect("review the commit alone");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some("Topic three")
    });
    back_to_repository(cx, handle);
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t4);
    let cx = &mut restarted;

    open_menu_listing(
        cx,
        handle,
        &t4,
        "Topic four",
        "proofread-review-preset/since",
    );
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-preset/since").as_deref(),
            Some("New since your last review"),
            "counted from the review with work, not from the one that holds none"
        );
    })
    .expect("the item");
}

const TOPIC_ROW: &str = "proofread-sidebar-ref/refs/heads/topic";

#[gpui_kit::test]
fn a_right_click_on_a_sidebar_branch_offers_only_that_branches_reviews(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    open_until_listing(
        cx,
        handle,
        "proofread-review-preset/branch",
        |window, cx| window.right_click(TOPIC_ROW, cx),
    );
    let ids = menu_ids(cx, handle);
    assert!(
        !ids.iter().any(|id| id == "proofread-review-preset/commit"),
        "the branch's items, and not a commit's own: {ids:?}"
    );
    assert!(
        ids.iter().any(|id| id == "proofread-review-preset/branch"),
        "{ids:?}"
    );
    assert!(
        !ids.iter().any(|id| {
            id.starts_with("proofread-review-preset/up-to-here")
                || id.starts_with("proofread-review-preset/to-tip")
        }),
        "no \"here\" in a menu that is about a branch: {ids:?}"
    );
}

#[gpui_kit::test]
fn the_branch_rows_menu_offers_hide_check_out_and_copy_after_its_reviews(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    open_until_listing(
        cx,
        handle,
        "proofread-review-preset/branch",
        |window, cx| window.right_click(TOPIC_ROW, cx),
    );
    cx.update_window(handle, |_, window, _| {
        let label = |id: &str| window.find(id.to_owned()).label().map(str::to_owned);
        assert_eq!(
            label("proofread-sidebar-branch-command/hide").as_deref(),
            Some("Hide from graph")
        );
        assert_eq!(
            label("proofread-sidebar-branch-command/check-out").as_deref(),
            Some("Check out")
        );
        assert_eq!(
            label("proofread-sidebar-branch-command/copy").as_deref(),
            Some("Copy branch name")
        );
        let top = |id: &str| window.find(id.to_owned()).bounds().top();
        assert!(
            top("proofread-review-preset/branch") < top("proofread-sidebar-branch-command/hide"),
            "the reviews come first"
        );
    })
    .expect("the branch commands");
}

#[gpui_kit::test]
fn shift_f10_on_the_branch_under_the_sidebar_cursor_opens_its_reviews(cx: &mut TestAppContext) {
    let fixture = branched();
    let handle = open_branched(cx, &fixture);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Shift-Tab from the list column reaches the sidebar: main is first,
        // then topic.
        window.press("shift-tab", cx);
        window.render_frame(cx);
        window.press("down", cx);
    })
    .expect("put the cursor on topic");
    open_until_listing(
        cx,
        handle,
        "proofread-review-preset/branch",
        |window, cx| window.press("shift-f10", cx),
    );
    let ids = menu_ids(cx, handle);
    assert!(
        !ids.iter().any(|id| id == "proofread-review-preset/commit"),
        "{ids:?}"
    );
    press_key(cx, handle, "escape");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-review-preset/branch").is_none(),
            "Esc closes the menu"
        );
    })
    .expect("the menu is closed");
}

#[gpui_kit::test]
fn a_branch_row_counts_the_commits_added_past_a_review_with_work(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_from_menu(cx, handle, &fixture, true);
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let t4 = push_commit(&fixture, "refs/heads/topic", t3, "t4.txt", "Topic four");
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t4);
    settle_until(&mut restarted, handle, |window, _| {
        label_of(window, TOPIC_ROW).as_deref() == Some("topic · 2 new")
    });
}

#[gpui_kit::test]
fn what_is_new_on_a_branch_stays_with_its_repository(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    review_topic_from_menu(cx, handle, &fixture, true);
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t3);
    let cx = &mut restarted;
    settle_until(cx, handle, |window, _| {
        label_of(window, TOPIC_ROW).as_deref() == Some("topic · 1 new")
    });

    let other = branched();
    let own = push_commit(
        &other,
        "refs/heads/main",
        other.main_tip,
        "own.txt",
        "Only in the other",
    );
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, other.dir.path());
    })
    .expect("open the other repository");
    let own_row = commit_row(&own);
    settle_until(cx, handle, |window, _| {
        window.try_find(own_row.clone()).is_some() && label_of(window, TOPIC_ROW).is_some()
    });
    for _ in 0..50 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(label_of(window, TOPIC_ROW).as_deref(), Some("topic"));
    })
    .expect("the other repository's topic row");
    open_menu_listing(
        cx,
        handle,
        &other.t2,
        "Topic two",
        "proofread-review-preset/branch",
    );
    let ids = menu_ids(cx, handle);
    assert!(
        !ids.iter().any(|id| id == "proofread-review-preset/since"),
        "nothing new in a repository whose topic was never reviewed: {ids:?}"
    );
}

#[gpui_kit::test]
fn a_branch_row_says_nothing_new_for_a_review_without_work(cx: &mut TestAppContext) {
    let fixture = branched();
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/commit",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx);
    })
    .expect("review the commit alone");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").is_some()
    });
    back_to_repository(cx, handle);
    let t3 = push_commit(
        &fixture,
        "refs/heads/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t3);
    // The reads are in the background: give them time to be wrong.
    for _ in 0..50 {
        restarted.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    restarted
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(label_of(window, TOPIC_ROW).as_deref(), Some("topic"));
        })
        .expect("the row");
}

fn holds_a_whole_id(text: &str) -> bool {
    let mut run = 0;
    for character in text.chars() {
        run = if character.is_ascii_hexdigit() {
            run + 1
        } else {
            0
        };
        if run >= 40 {
            return true;
        }
    }
    false
}

#[gpui_kit::test]
fn a_commit_reviews_header_has_no_chips_whole_ids_or_update_and_comparison_holds_the_rest(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let root = state_root();
    let handle = open_with_state(cx, root.path());
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window, _| {
        window.find_all_by_role(Role::ListItem).len() >= 2
    });
    open_menu_listing(
        cx,
        handle,
        &fixture.topic_tip,
        "Propose the feature",
        "proofread-review-preset/commit",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/commit", cx);
    })
    .expect("choose This commit alone");
    settle_until(cx, handle, |window, _| {
        window.try_find("proofread-branch-title").is_some()
            && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
    });
    render_settled(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let header = window.find("proofread-review-header").bounds();
        for id in ["proofread-branch-feature", "proofread-branch-target"] {
            assert!(
                window.try_find(id).is_none(),
                "{id} is no chip of the header"
            );
        }
        assert!(
            window.try_find("proofread-revision-update").is_none(),
            "a commit never moves: no Update review"
        );
        for element in window.elements() {
            let inside = element.bounds();
            if inside.origin.y >= header.origin.y && inside.bottom() <= header.bottom() {
                let label = element.label().unwrap_or_default();
                assert!(
                    !holds_a_whole_id(label),
                    "a whole id in the header: {label}"
                );
            }
        }
        assert!(
            label_of(window, "proofread-review-detail")
                .is_some_and(|line| line.contains(&short(&fixture.topic_tip))),
            "the detail line says which commit"
        );
        for element in window.find_all_by_role(Role::Label) {
            let label = element.label().unwrap_or_default();
            if element.visible() && label.contains(" → ") {
                assert!(!holds_a_whole_id(label), "a whole id in the band: {label}");
            }
        }
    })
    .expect("the commit review's header");
    open_comparison(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-branch-copy-ids").is_some());
        assert!(
            !support::is_chosen(window, "proofread-branch-mode/merge-base")
                && !support::is_chosen(window, "proofread-branch-mode/tip-to-tip"),
            "a commit has no base to switch"
        );
    })
    .expect("the commit's comparison");
}

#[gpui_kit::test]
fn a_branch_reviews_comparison_holds_the_merge_base_the_ids_and_the_base_switch(
    cx: &mut TestAppContext,
) {
    let fixture = diverged();
    let handle = reviewing_topic(cx, &fixture);
    render_settled(cx, handle);
    open_comparison(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-branch-merge-base").as_deref(),
            Some(format!("Merge base {}", short(&fixture.root)).as_str())
        );
        assert!(window.try_find("proofread-branch-copy-ids").is_some());
        assert!(support::is_chosen(
            window,
            "proofread-branch-mode/merge-base"
        ));
        assert!(window.try_find("proofread-revision-check").is_some());
    })
    .expect("the branch's comparison");
}

const AGENT_ROW: &str = "proofread-sidebar-ref/refs/heads/agent/topic";
const AGENT_BADGE: &str = "proofread-sidebar-new/refs/heads/agent/topic";
const AGENT_FOLDER: &str = "proofread-sidebar-folder/refs/heads/agent/";

fn two_agent_commits(
    cx: &mut TestAppContext,
) -> (Branched, TempDir, TestAppContext, AnyWindowHandle) {
    let fixture = branched();
    fixture
        .repository
        .find_branch("topic", git2::BranchType::Local)
        .expect("topic")
        .rename("agent/topic", false)
        .expect("move topic into a folder");
    let root = state_root();
    let handle = open_branched_with_state(cx, &fixture, root.path());
    open_menu_listing(
        cx,
        handle,
        &fixture.t2,
        "Topic two",
        "proofread-review-preset/branch",
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-preset/branch", cx);
    })
    .expect("choose the whole branch");
    settle_until(cx, handle, |window, _| {
        label_of(window, "proofread-branch-title").as_deref() == Some("agent/topic into main")
            && label_of(window, "proofread-file-indicator").is_some()
    });
    support::write_finding_on(cx, handle, 2);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("Say why the feature is needed", cx);
        window.press("secondary-enter", cx);
    })
    .expect("write a finding");
    settle_until(cx, handle, |window, _| {
        visible_label(window, "Findings · 1")
    });
    cx.run_until_parked();
    back_to_repository(cx, handle);
    let t3 = push_commit(
        &fixture,
        "refs/heads/agent/topic",
        fixture.t2,
        "t3.txt",
        "Topic three",
    );
    let t4 = push_commit(
        &fixture,
        "refs/heads/agent/topic",
        t3,
        "t4.txt",
        "Topic four",
    );
    let (mut restarted, handle) = restart_on_repository(cx, root.path(), &t4);
    settle_until(&mut restarted, handle, |window, _| {
        label_at(window, AGENT_ROW).is_some_and(|label| label.contains("2 new"))
    });
    (fixture, root, restarted, handle)
}

fn label_at(window: &gpui_kit::Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

fn scoped_review_opened(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    settle_until(cx, handle, |window, _| {
        scope_on(window).is_some_and(|(on, label)| on && label.contains("2 commits"))
    });
}

#[gpui_kit::test]
fn a_new_badge_sums_onto_its_folder_and_a_click_opens_the_scoped_review(cx: &mut TestAppContext) {
    let (_fixture, _root, mut cx, handle) = two_agent_commits(cx);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_at(window, AGENT_FOLDER).as_deref(),
            Some("agent/ · 1 · 2 new")
        );
        assert!(
            label_at(window, "proofread-sidebar-section/branches")
                .is_some_and(|label| label.contains("2 new")),
            "the heading: {:?}",
            label_at(window, "proofread-sidebar-section/branches")
        );
        assert!(
            label_at(window, "proofread-review-switch")
                .is_some_and(|label| label.contains("2 updated")),
            "the title bar: {:?}",
            label_at(window, "proofread-review-switch")
        );
        assert_eq!(label_at(window, AGENT_BADGE).as_deref(), Some("2 new"));
    })
    .expect("the badges");
    cx.update_window(handle, |_, window, cx| window.click(AGENT_BADGE, cx))
        .expect("click the badge");
    scoped_review_opened(&mut cx, handle);
}

#[gpui_kit::test]
fn enter_on_a_branch_with_new_commits_opens_the_scoped_review(cx: &mut TestAppContext) {
    let (_fixture, _root, mut cx, handle) = two_agent_commits(cx);
    cx.update_window(handle, |_, window, cx| {
        // Shift-Tab reaches the sidebar: main, other, the agent/ folder, then
        // its branch.
        window.press("shift-tab", cx);
        window.render_frame(cx);
        for _ in 0..3 {
            window.press("down", cx);
        }
        window.press("enter", cx);
    })
    .expect("press Enter on the row");
    scoped_review_opened(&mut cx, handle);
}

#[gpui_kit::test]
fn ctrl_shift_n_reviews_whats_new_and_the_palette_lists_it(cx: &mut TestAppContext) {
    let (_fixture, _root, mut cx, handle) = two_agent_commits(cx);
    cx.update_window(handle, |_, window, cx| {
        let label = support::command_label(window, cx, "review what", "review-whats-new")
            .expect("the palette lists the command");
        assert!(label.contains("Review what's new"), "{label}");
        window.press("secondary-shift-n", cx);
    })
    .expect("press the key");
    scoped_review_opened(&mut cx, handle);
}
