//! UI integration tests: a repository on another host, read through the
//! helper.
//!
//! The helper is `proofread_remote::serve` on a thread, reached through a
//! connector made of two pipes, so the window's reads cross the real protocol
//! without ssh. The repository is a temporary one on this disk, named as
//! `ssh://test/<path>`.

use crate::support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};
use proofread::{RemoteLocation, RepositoryLocation};
use proofread_remote_client::{Alias, Channel, Connector};
use tempfile::TempDir;

/// A repository with `subjects` committed in order, oldest first.
fn repository(dir: &Path, subjects: &[&str]) {
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir, &options).expect("a new repository");
    let author = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_700_000_000, 0),
    )
    .expect("a signature");
    let mut parent = None;
    for (index, subject) in subjects.iter().enumerate() {
        std::fs::write(dir.join("notes.txt"), format!("{index}\n")).expect("write a file");
        let mut index = repository.index().expect("the index");
        index
            .add_path(Path::new("notes.txt"))
            .expect("stage the file");
        index.write().expect("write the index");
        let tree = repository
            .find_tree(index.write_tree().expect("write the tree"))
            .expect("the tree");
        let parents: Vec<_> = parent.iter().collect();
        let id = repository
            .commit(Some("HEAD"), &author, &author, subject, &tree, &parents)
            .expect("commit");
        parent = Some(repository.find_commit(id).expect("the commit"));
    }
}

/// The helper on a thread, through two pipes: what ssh would carry. Every
/// helper it starts is counted in `started`.
///
/// The window asks for `asked`, a path that exists nowhere on this disk; a relay
/// on the request pipe names `real` to the helper instead, and one on the
/// answers names `asked` back. A history can then
/// only appear if it was read through the helper.
fn in_process(started: Arc<AtomicUsize>, asked: String, real: String) -> Arc<dyn Connector> {
    /// Copy lines from `from` to `to`, naming `to_name` where they say `from_name`.
    fn relay(
        from: impl std::io::Read + Send + 'static,
        mut to: impl std::io::Write + Send + 'static,
        from_name: String,
        to_name: String,
    ) {
        use std::io::BufRead as _;
        std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(from);
            let mut line = String::new();
            while lines.read_line(&mut line).is_ok_and(|read| read > 0) {
                let rewritten = line.replace(&from_name, &to_name);
                if to.write_all(rewritten.as_bytes()).is_err() {
                    break;
                }
                line.clear();
            }
        });
    }
    Arc::new(move |_: &Alias| {
        started.fetch_add(1, Ordering::SeqCst);
        let pipe = |error: std::io::Error| proofread_git::Problem::new(error.to_string());
        let (helper_input, relay_output) = std::io::pipe().map_err(pipe)?;
        let (relay_input, app_output) = std::io::pipe().map_err(pipe)?;
        let (answers_input, helper_output) = std::io::pipe().map_err(pipe)?;
        let (app_input, answers_output) = std::io::pipe().map_err(pipe)?;
        std::thread::spawn(move || proofread_remote::serve(helper_input, helper_output));
        relay(relay_input, relay_output, asked.clone(), real.clone());
        relay(answers_input, answers_output, real.clone(), asked.clone());
        Ok(Channel::new(app_input, app_output))
    })
}

/// A connector whose helper reads the folder `root`, and the path the window
/// asks for instead: `/remote-only/repo`, which exists nowhere on this disk.
/// Everything under `root` is named under `/remote-only` both ways, so a linked
/// worktree beside the repository is renamed as well.
fn relayed(root: &Path, started: Arc<AtomicUsize>) -> (String, Arc<dyn Connector>) {
    let connector = in_process(
        started,
        "/remote-only".to_owned(),
        root.to_string_lossy().into_owned(),
    );
    ("/remote-only/repo".to_owned(), connector)
}

/// A folder holding the repository at `repo`, with `subjects` committed in
/// order on `main`.
fn remote_folder(subjects: &[&str]) -> TempDir {
    let root = TempDir::new().expect("a temporary folder");
    std::fs::create_dir(root.path().join("repo")).expect("the repository's folder");
    repository(&root.path().join("repo"), subjects);
    root
}

/// Open `ssh://test/remote-only/repo` on `root`'s repository and wait for its
/// history to list `subject`.
fn opened(
    cx: &mut TestAppContext,
    state: &TempDir,
    root: &TempDir,
    subject: &str,
) -> AnyWindowHandle {
    let (asked, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = open_remote(cx, state, Path::new(&asked), connector);
    assert!(
        settle_until(cx, handle, |window| shows(window, subject)),
        "the history is read through the helper"
    );
    handle
}

/// Commit `file` with `text` on a new branch `name` from `main`'s tip, leaving
/// the checkout on `main`.
fn branch_with_commit(dir: &Path, name: &str, file: &str, text: &str) {
    let repository = git2::Repository::open(dir).expect("the repository");
    let tip = repository
        .head()
        .expect("HEAD")
        .peel_to_commit()
        .expect("main's tip");
    repository.branch(name, &tip, false).expect("the branch");
    let blob = repository.blob(text.as_bytes()).expect("a blob");
    let mut builder = repository
        .treebuilder(Some(&tip.tree().expect("main's tree")))
        .expect("a tree builder");
    builder
        .insert(file, blob, git2::FileMode::Blob.into())
        .expect("add the file");
    let tree = repository
        .find_tree(builder.write().expect("write the tree"))
        .expect("the tree");
    let author = tip.author();
    repository
        .commit(
            Some(&format!("refs/heads/{name}")),
            &author,
            &author,
            &format!("Add {file}"),
            &tree,
            &[&tip],
        )
        .expect("commit on the branch");
}

fn label_of(window: &gpui_kit::Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

/// Open the window on `ssh://test<path>`, as `proofread ssh://test/…` does.
fn open_remote(
    cx: &mut TestAppContext,
    state: &TempDir,
    path: &Path,
    connector: Arc<dyn Connector>,
) -> AnyWindowHandle {
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    open_remote_with(cx, sources, state, path, connector).0
}

/// As [`open_remote`], with the extension `sources` the window loads.
fn open_remote_with(
    cx: &mut TestAppContext,
    sources: proofread::ExtensionSources,
    state: &TempDir,
    path: &Path,
    connector: Arc<dyn Connector>,
) -> (AnyWindowHandle, gpui_kit::Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    let address = format!("ssh://test{}", path.display());
    let remote = RemoteLocation::parse(&address)
        .expect("a remote address")
        .expect("a usable remote address");
    let store = Some(proofread::StateStore::at(
        state.path().join("state/workspace.json"),
    ));
    let opening = cx.update(|cx| {
        proofread::open_with_location(
            sources,
            store,
            RepositoryLocation::Remote(remote),
            connector,
            cx,
        )
    });
    support::settle_opening(cx, opening)
}

/// Run queued work until `done` holds, rendering a frame each time. The reads
/// run on the helper's threads, so the bound is wall-clock.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&gpui_kit::Window) -> bool,
) -> bool {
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
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

fn shows(window: &gpui_kit::Window, name: &str) -> bool {
    !support::find_all_by_name(window, name).is_empty()
}

#[gpui_kit::test]
fn a_remote_repository_named_on_the_command_line_shows_its_history(cx: &mut TestAppContext) {
    let root = remote_folder(&[
        "Begin the notes",
        "Keep the notes short",
        "Read the notes over ssh",
    ]);
    let state = TempDir::new().expect("a temporary state folder");
    let started = Arc::new(AtomicUsize::new(0));
    let (asked, connector) = relayed(root.path(), Arc::clone(&started));
    let handle = open_remote(cx, &state, Path::new(&asked), connector);
    let subjects = [
        "Begin the notes",
        "Keep the notes short",
        "Read the notes over ssh",
    ];
    let shown = settle_until(cx, handle, |window| {
        subjects.iter().all(|subject| shows(window, subject))
    });
    assert!(
        shown,
        "the history lists every commit, though the window named a path that exists nowhere \
         here: only the helper can have read it"
    );
    assert!(
        started.load(Ordering::SeqCst) >= 1,
        "the history was read through the connector"
    );
}

#[gpui_kit::test]
fn a_remote_repository_is_not_saved_under_its_bare_path(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    let repo = root.path().join("repo");
    let state = TempDir::new().expect("a temporary state folder");
    let (asked, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = open_remote(cx, &state, Path::new(&asked), connector);
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    // Hiding the sidebar saves the workspace, so a file that lacks the remote
    // repository is a file that was written without it.
    cx.update_window(handle, |_, window, cx| window.press("ctrl-b", cx))
        .expect("press in the Proofread window");
    let file = state.path().join("state/workspace.json");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && !file.exists() {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let saved = std::fs::read_to_string(&file).expect("the workspace was saved");
    assert!(saved.contains("collapsed"), "the layout was saved: {saved}");
    for path in [repo.to_string_lossy(), asked.as_str().into()] {
        assert!(
            !saved.contains(path.as_ref()),
            "a path on another host would reopen as a local one: {saved}"
        );
    }
}

#[gpui_kit::test]
fn a_remote_commit_shows_its_files(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Keep the notes short"]);
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Keep the notes short");
    // The window selects the newest commit; its one file is read through the
    // helper, and the comparison is prepared here.
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
        }),
        "the commit's changed file is listed"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(shows(window, "notes.txt"), "the file is named");
        assert!(
            !shows(window, "This is not available for remote repositories yet."),
            "no read is refused"
        );
    })
    .expect("read the Proofread window");
}

#[gpui_kit::test]
fn a_remote_branch_review_compares_two_branches(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    // The branches come from the catalog, read through the helper.
    for row in [
        "proofread-branch-target/refs/heads/main",
        "proofread-branch-feature/refs/heads/topic",
    ] {
        assert!(
            settle_until(cx, handle, |window| window.try_find(row).is_some()),
            "{row} is offered"
        );
        cx.update_window(handle, |_, window, cx| {
            window.click(row, cx);
            window.render_frame(cx);
        })
        .expect("choose a branch");
    }
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-branch-review").is_some()
                && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
        }),
        "the branch review shows the feature's one file"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(shows(window, "topic.txt"), "the feature's file is named");
    })
    .expect("read the Proofread window");
}

#[gpui_kit::test]
fn a_remote_repository_switches_to_its_linked_worktree(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(
        &root.path().join("repo"),
        "review",
        "review.txt",
        "review\n",
    );
    {
        let repository = git2::Repository::open(root.path().join("repo")).expect("the repository");
        let reference = repository
            .find_reference("refs/heads/review")
            .expect("the review branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        repository
            .worktree("review", &root.path().join("review"), Some(&options))
            .expect("a linked worktree beside the repository");
    }
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-worktree/review").is_some()
        }),
        "the linked worktree is listed from the helper's catalog"
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/review", cx)
    })
    .expect("choose the linked worktree");
    assert!(
        settle_until(cx, handle, |window| {
            support::worktree_is_current(window, "review") && shows(window, "Add review.txt")
        }),
        "the linked worktree is open, read through the helper"
    );
}

#[gpui_kit::test]
fn a_remote_file_is_followed_through_its_history(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Keep the notes short", "Trim the notes"]);
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Trim the notes");
    assert!(
        settle_until(cx, handle, |window| window
            .try_find("proofread-follow-file")
            .is_some()),
        "the file scope is offered beside the commit"
    );
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-follow-file", cx)
    })
    .expect("follow the file");
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-follow-summary").as_deref()
                == Some("3 commits changed this file · newest first")
        }),
        "the file's history is read through the helper"
    );
}

#[gpui_kit::test]
fn check_out_is_not_offered_for_a_remote_repository(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::command_label(window, cx, "check out", "check-out-branch").as_deref(),
            Some(
                "Check out branch… · Unavailable: Check out isn't available for remote \
                 repositories yet."
            ),
            "the palette lists the command and says why it cannot run"
        );
        // Its key explains itself instead of offering branches to check out.
        window.press("ctrl-shift-c", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-picker").is_none(),
            "no branch is offered to check out"
        );
        assert!(
            shows(
                window,
                "Check out isn't available for remote repositories yet."
            ),
            "the key says why"
        );
    })
    .expect("ask for a check out");
}

#[gpui_kit::test]
fn a_remote_repository_lists_the_pull_requests_waiting_on_its_forge_remote(
    cx: &mut TestAppContext,
) {
    use proofread_github_standin::{GitHub, Waiting};

    let root = remote_folder(&["Begin the notes"]);
    git2::Repository::open(root.path().join("repo"))
        .expect("the repository")
        .remote("origin", "https://github.com/octo/proofread.git")
        .expect("an origin on GitHub");
    let github = GitHub::serving([]).with_waiting(
        "octo",
        "proofread",
        vec![Waiting {
            number: 12,
            title: "Add the pull request reader",
            author: "ada",
        }],
    );
    let state = TempDir::new().expect("a temporary state folder");
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"))
            .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"))
            .with_forge_api_base("github", github.url());
    let (asked, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let (handle, view) = open_remote_with(cx, sources, &state, Path::new(&asked), connector);
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.connect_forge_account("github", "ghp_exampleAccessToken0123456789")
        })
    })
    .expect("keep the account");
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    // The account came after the window's first read of the list.
    support::run_command_via(cx, handle, "Refresh what is waiting");
    let listed = settle_until_picker(cx, handle, |window| {
        window.try_find("proofread-waiting-choice/12").is_some()
    });
    assert!(
        listed,
        "the pull requests waiting on the helper's `origin` are listed"
    );
}

/// As [`settle_until`], with the review picker open while `done` looks.
fn settle_until_picker(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&gpui_kit::Window) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.click("proofread-review-switch", cx);
                window.render_frame(cx);
                let reached = done(window);
                window.press("escape", cx);
                window.render_frame(cx);
                reached
            })
            .expect("render the Proofread window");
        if reached {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}
