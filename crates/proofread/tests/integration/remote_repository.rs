//! UI integration tests: a repository on another host, read through the
//! helper.
//!
//! The helper is `proofread_remote::serve` on a thread, reached through a
//! connector made of two pipes, so the window's reads cross the real protocol
//! without ssh. The repository is a temporary one on this disk, named as
//! `ssh://test/<path>`.

use crate::support;
use crate::support::plugins::{click, press, type_text};

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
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
    in_process_with_budget(started, asked, real, proofread_remote::CONTENT_BUDGET)
}

/// [`in_process`], whose helper keeps a review's loaded content up to `budget`
/// encoded bytes: a small one shows what is past it without megabytes.
fn in_process_with_budget(
    started: Arc<AtomicUsize>,
    asked: String,
    real: String,
    budget: usize,
) -> Arc<dyn Connector> {
    Arc::new(move |_: &Alias| {
        started.fetch_add(1, Ordering::SeqCst);
        let (app_input, app_output) = relayed_helper(&asked, &real, budget)?;
        Ok(Channel::new(app_input, app_output))
    })
}

/// The helper on a thread behind the relays [`in_process`] describes: the
/// app's end to read answers from, and its end to write requests to.
fn relayed_helper(
    asked: &str,
    real: &str,
    budget: usize,
) -> Result<(std::io::PipeReader, std::io::PipeWriter), proofread_git::Problem> {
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
    let pipe = |error: std::io::Error| proofread_git::Problem::new(error.to_string());
    let (helper_input, relay_output) = std::io::pipe().map_err(pipe)?;
    let (relay_input, app_output) = std::io::pipe().map_err(pipe)?;
    let (answers_input, helper_output) = std::io::pipe().map_err(pipe)?;
    let (app_input, answers_output) = std::io::pipe().map_err(pipe)?;
    std::thread::spawn(move || {
        proofread_remote::serve_with_budget(helper_input, helper_output, budget)
    });
    relay(relay_input, relay_output, asked.to_owned(), real.to_owned());
    relay(
        answers_input,
        answers_output,
        real.to_owned(),
        asked.to_owned(),
    );
    Ok((app_input, app_output))
}

/// A link to the host `test` that the test can take down, bring back, and cut
/// without telling either end.
#[derive(Clone, Default)]
struct Link {
    /// While set, ssh cannot reach the host: it exits before the helper starts.
    down: Arc<std::sync::atomic::AtomicBool>,
    /// How many helpers were started.
    opened: Arc<AtomicUsize>,
    /// Every connection up to this number has silently dropped: it reads as
    /// ended at its next answer.
    cut_through: Arc<AtomicUsize>,
}

impl Link {
    /// Drop every connection made so far, as a link that went away while
    /// nothing was being read.
    fn cut(&self) {
        self.cut_through
            .store(self.opened.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    /// A connector over this link to the helper reading `root`, named
    /// `/remote-only` to the window as in [`relayed`].
    fn connector(&self, root: &Path) -> Arc<dyn Connector> {
        /// The app's end of one connection, which ends once the link is cut.
        struct Cuttable {
            inner: std::io::PipeReader,
            number: usize,
            cut_through: Arc<AtomicUsize>,
        }
        impl std::io::Read for Cuttable {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let cut = |this: &Self| this.number <= this.cut_through.load(Ordering::SeqCst);
                if cut(self) {
                    return Ok(0);
                }
                let read = self.inner.read(buffer)?;
                Ok(if cut(self) { 0 } else { read })
            }
        }
        let link = self.clone();
        let real = root.to_string_lossy().into_owned();
        Arc::new(move |_: &Alias| {
            if link.down.load(Ordering::SeqCst) {
                return Ok(Channel::new(std::io::empty(), std::io::sink()));
            }
            let number = link.opened.fetch_add(1, Ordering::SeqCst) + 1;
            let (answers, requests) =
                relayed_helper("/remote-only", &real, proofread_remote::CONTENT_BUDGET)?;
            let answers = Cuttable {
                inner: answers,
                number,
                cut_through: Arc::clone(&link.cut_through),
            };
            Ok(Channel::new(answers, requests))
        })
    }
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
    allow_remote_threads(cx);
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

/// A remote repository is opened on a thread of its own, which wakes the
/// window's task when the host is being set up and when the open is done; the
/// test scheduler accepts a wake from another thread only once parking is
/// allowed, as for any test that mixes in real I/O.
fn allow_remote_threads(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
}

/// [`support::settle_within`] for 30 seconds: the reads run on the helper's
/// threads, so the bound is wall-clock.
fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    done: impl FnMut(&gpui_kit::Window) -> bool,
) -> bool {
    support::settle_within(cx, handle, std::time::Duration::from_secs(30), done)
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

/// Read the id of a tip on the helper's disk, to identify its row in the window.
fn remote_row(repo: &Path, revision: &str) -> String {
    let oid = git2::Repository::open(repo)
        .expect("the helper's repo")
        .revparse_single(revision)
        .expect("the revision")
        .id();
    format!(
        "proofread-commit-row/{}",
        proofread_git::commit_comparison_id(&oid.to_string())
    )
}

#[gpui_kit::test]
fn hiding_a_remote_ref_changes_its_history_and_a_remote_range_is_reviewable(
    cx: &mut TestAppContext,
) {
    let root = remote_folder(&["Begin the notes", "Second note", "Third note"]);
    let repo = root.path().join("repo");
    branch_with_commit(&repo, "topic", "extra.txt", "branch only\n");
    let state = TempDir::new().expect("state folder");
    let handle = opened(cx, &state, &root, "Add extra.txt");
    let topic = remote_row(&repo, "topic");
    let main = remote_row(&repo, "main");
    let parent = remote_row(&repo, "main^");
    cx.update_window(handle, |_, window, cx| {
        support::show_sidebar(window, cx);
        window.hover("proofread-sidebar-ref/refs/heads/topic", cx);
        window.render_frame(cx);
    })
    .expect("reveal the branch's eye");
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    assert!(
        settle_until(cx, handle, |window| window.try_find(main.clone()).is_some()
            && window.try_find(topic.clone()).is_none()),
        "the helper excludes only the hidden branch's commit"
    );
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    assert!(
        settle_until(cx, handle, |window| window
            .try_find(topic.clone())
            .is_some()),
        "showing the branch restores its tip"
    );
    cx.update_window(handle, |_, window, cx| {
        window.click(main.clone(), cx);
        window.click_with_modifiers(parent.clone(), gpui_kit::Modifiers::shift(), cx);
    })
    .expect("select the two newest main commits");
    assert!(
        settle_until(cx, handle, |window| window
            .try_find("proofread-range-review")
            .is_some_and(|button| button.disabled() != Some(true))
            && window.try_find("proofread-range-totals").is_some()),
        "the helper finds the holding branch and reads the combined diff"
    );
    click(cx, handle, "proofread-range-review");
    assert!(
        settle_until(cx, handle, |window| window
            .try_find("proofread-branch-review")
            .is_some()
            && label_of(window, "proofread-file-indicator").as_deref()
                == Some("File 1 of 1")),
        "the pinned remote range opens"
    );
}

/// Open the window as the next run does: no repository named, the same state
/// folder, the helper reached through `connector`.
fn restart_remote(
    cx: &mut TestAppContext,
    state: &TempDir,
    connector: Arc<dyn Connector>,
) -> AnyWindowHandle {
    cx.update(proofread::init);
    allow_remote_threads(cx);
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let store = Some(proofread::StateStore::at(
        state.path().join("state/workspace.json"),
    ));
    let opening = cx.update(|cx| proofread::open_with_connector(sources, store, connector, cx));
    support::settle_opening(cx, opening).0
}

/// Compare `main` with `topic`, and wait for the review of its one file.
fn compare_topic(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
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
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
        }),
        "the branch review shows the feature's one file"
    );
}

/// Compare `main` with `topic`, then write one finding on the topic's file and
/// mark it reviewed.
fn review_topic(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    compare_topic(cx, handle);
    press(cx, handle, "enter");
    cx.update_window(handle, |_, window, cx| window.press("shift-c", cx))
        .expect("start a finding on the change");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input(words, cx);
        window.press("ctrl-enter", cx);
    })
    .expect("write and save");
    cx.run_until_parked();
    press(cx, handle, "r");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_restart_brings_back_a_remote_branch_review_with_its_finding_and_mark(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    review_topic(cx, handle, "Name the topic");
    cx.update_window(handle, |_, window, _| {
        assert!(
            shows(window, "Findings · 1"),
            "the finding is written before the restart"
        );
    })
    .expect("read the window");
    support::wait_for_file(cx, &state.path().join("state/workspace.json"));
    cx.run_until_parked();

    // The first run is never closed: the next one starts from what reached the
    // disk, and reaches the host through its own connector.
    let mut next = cx.new_app();
    let (_, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = restart_remote(&mut next, &state, connector);
    assert!(
        settle_until(&mut next, handle, |window| {
            window.try_find("proofread-branch-review").is_some()
                && label_of(window, "proofread-files-coverage").is_some()
        }),
        "the remote review is open again"
    );
    next.update_window(handle, |_, window, cx| {
        assert!(shows(window, "Findings · 1"), "its finding is there");
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some("1 of 1 reviewed · 1 by you"),
            "and its reviewed mark"
        );
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        let row = window
            .try_find(
                support::review_row(window, "topic into main · ")
                    .expect("the review is listed in the review picker"),
            )
            .expect("the review's row");
        assert!(
            row.label()
                .is_some_and(|label| label.starts_with("topic into main · Drafting")),
            "listed under Started, by its name and where it stands: {:?}",
            row.label()
        );
    })
    .expect("read the review picker");
    let saved = std::fs::read_to_string(state.path().join("state/workspace.json"))
        .expect("the workspace was saved");
    assert!(
        saved.contains("ssh://test/remote-only/repo/.git"),
        "the repository is saved under its host: {saved}"
    );
}

#[gpui_kit::test]
fn new_since_reopens_the_remote_review_with_its_finding(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    let repo = root.path().join("repo");
    branch_with_commit(&repo, "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    review_topic(cx, handle, "Explain the original change");
    assert!(settle_until(cx, handle, |window| shows(
        window,
        "Findings · 1"
    )));
    click(cx, handle, "proofread-titlebar-repository");
    assert!(settle_until(cx, handle, |window| window
        .try_find("proofread-branch-review")
        .is_none()));
    extend_branch(&repo, "topic", "more.txt", "new work\n");
    let mut next = cx.new_app();
    let handle = opened(&mut next, &state, &root, "Add more.txt");
    next.update_window(handle, |_, window, cx| support::show_sidebar(window, cx))
        .expect("show the branch");
    let badge = "proofread-sidebar-new/refs/heads/topic";
    assert!(
        settle_until(&mut next, handle, |window| label_of(window, badge)
            .as_deref()
            == Some("1 new")),
        "the helper counts new work on topic"
    );
    click(&mut next, handle, badge);
    assert!(
        settle_until(&mut next, handle, |window| window
            .try_find("proofread-review-scope/new")
            .is_some_and(|scope| scope.checked() == Some(true))
            && shows(window, "Findings · 1")
            && label_of(window, "proofread-file-indicator").as_deref()
                == Some("File 1 of 1")),
        "the scope reopens the existing remote review, showing only the new file without losing its finding"
    );
}

#[gpui_kit::test]
fn a_helper_reporting_a_local_commondir_still_gets_the_hosts_own_identity(cx: &mut TestAppContext) {
    // A local repository, reviewed first, with a finding in its draft.
    let local = remote_folder(&["Begin the notes"]);
    branch_with_commit(&local.path().join("repo"), "topic", "topic.txt", "topic\n");
    let local_root = local.path().canonicalize().expect("the local folder");
    let state = TempDir::new().expect("a temporary state folder");
    cx.update(proofread::init);
    allow_remote_threads(cx);
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let store = Some(proofread::StateStore::at(
        state.path().join("state/workspace.json"),
    ));
    let opening = cx
        .update(|cx| proofread::open_with_repository(sources, store, local_root.join("repo"), cx));
    let handle = support::settle_opening(cx, opening).0;
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the local history is read"
    );
    review_topic(cx, handle, "A local finding");
    let drafts = |state: &TempDir| -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut stack = vec![state.path().join("state")];
        while let Some(directory) = stack.pop() {
            for entry in std::fs::read_dir(&directory)
                .into_iter()
                .flatten()
                .flatten()
            {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if std::fs::read_to_string(&path)
                    .is_ok_and(|text| text.contains("A local finding"))
                {
                    found.push((path.clone(), std::fs::read(&path).expect("read")));
                }
            }
        }
        found
    };
    cx.run_until_parked();
    let before = drafts(&state);
    assert_eq!(before.len(), 1, "one draft holds the local finding");

    // A helper whose repository reports the local repository's own commondir.
    let other = remote_folder(&["Begin the notes"]);
    branch_with_commit(&other.path().join("repo"), "topic", "topic.txt", "topic\n");
    let started = Arc::new(AtomicUsize::new(0));
    let connector = in_process(
        started,
        local_root.to_string_lossy().into_owned(),
        other.path().to_string_lossy().into_owned(),
    );
    let mut next = cx.new_app();
    next.update(proofread::init);
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let store = Some(proofread::StateStore::at(
        state.path().join("state/workspace.json"),
    ));
    let address = format!("ssh://test{}", local_root.join("repo").display());
    let remote = RemoteLocation::parse(&address)
        .expect("a remote address")
        .expect("a usable remote address");
    let opening = next.update(|cx| {
        proofread::open_with_location(
            sources,
            store,
            RepositoryLocation::Remote(remote),
            connector,
            cx,
        )
    });
    let handle = support::settle_opening(&mut next, opening).0;
    assert!(
        settle_until(&mut next, handle, |window| shows(window, "Begin the notes")),
        "the remote history is read"
    );
    review_topic(&mut next, handle, "A remote finding");
    next.update_window(handle, |_, window, _| {
        assert!(
            shows(window, "Findings · 1"),
            "the remote review starts from no findings of its own"
        );
    })
    .expect("read the window");
    next.run_until_parked();
    assert_eq!(
        drafts(&state),
        before,
        "the local repository's draft is untouched"
    );
    let remote_draft = {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(state.path().join("state/drafts"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Ok(text) = std::fs::read_to_string(entry.path())
                && text.contains("A remote finding")
            {
                found.push(text);
            }
        }
        found
    };
    assert_eq!(
        remote_draft.len(),
        1,
        "the remote finding has a draft of its own"
    );
    assert!(
        remote_draft[0].contains(&format!(
            "\"git/ssh://test{}/.git\"",
            local_root.join("repo").display()
        )),
        "kept under the host's own identity: {}",
        remote_draft[0]
    );
}

/// A workspace file whose `active` is a remote checkout but whose review is of
/// a local repository must not show that review, or its local draft.
#[gpui_kit::test]
fn a_saved_review_of_another_repository_than_the_active_one_is_not_resumed(
    cx: &mut TestAppContext,
) {
    let local = remote_folder(&["Begin the notes"]);
    branch_with_commit(&local.path().join("repo"), "topic", "topic.txt", "topic\n");
    let local_root = local.path().canonicalize().expect("the local folder");
    let state = TempDir::new().expect("a temporary state folder");
    cx.update(proofread::init);
    allow_remote_threads(cx);
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let file = state.path().join("state/workspace.json");
    let store = Some(proofread::StateStore::at(file.clone()));
    let opening = cx
        .update(|cx| proofread::open_with_repository(sources, store, local_root.join("repo"), cx));
    let handle = support::settle_opening(cx, opening).0;
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the local history is read"
    );
    review_topic(cx, handle, "A local finding");
    cx.run_until_parked();
    support::wait_for_file(cx, &file);
    cx.run_until_parked();

    // Point `active` at a remote checkout, leaving the local review as it is.
    let mut document: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("saved")).expect("json");
    document["active"] = serde_json::json!({
        "repository": "ssh://test/remote-only/repo/.git",
        "worktree": "/remote-only/repo",
        "host": "test",
    });
    assert!(
        document.get("review").is_some(),
        "a review is saved: {document}"
    );
    std::fs::write(&file, document.to_string()).expect("craft the workspace");

    let other = remote_folder(&["Begin the notes"]);
    branch_with_commit(&other.path().join("repo"), "topic", "topic.txt", "topic\n");
    let mut next = cx.new_app();
    let (_, connector) = relayed(other.path(), Arc::new(AtomicUsize::new(0)));
    let handle = restart_remote(&mut next, &state, connector);
    assert!(
        settle_until(&mut next, handle, |window| shows(window, "Begin the notes")),
        "the remote history is read"
    );
    next.run_until_parked();
    next.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-branch-review").is_none(),
            "the local review is not shown under the remote repository"
        );
        assert!(
            window.try_find("proofread-resume-findings").is_none(),
            "nor is its local draft listed"
        );
        assert!(
            window.try_find("proofread-resume-status").is_none(),
            "and nothing is being reopened"
        );
    })
    .expect("read the window");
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
    cx.update_window(handle, |_, window, cx| {
        support::show_sidebar(window, cx);
        window.right_click("proofread-sidebar-ref/refs/heads/topic", cx);
    })
    .expect("open the branch menu");
    assert!(
        settle_until(cx, handle, |window| label_of(
            window,
            "proofread-review-reason/command/check-out"
        )
        .as_deref()
            == Some("Check out isn't available for remote repositories yet.")),
        "the sidebar does not offer a write on the host either"
    );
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

/// Wait until `file` holds something other than `before`; the window did not
/// save when it does not.
fn wait_for_change(cx: &mut TestAppContext, file: &Path, before: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if std::fs::read_to_string(file).is_ok_and(|now| now != before) {
            return;
        }
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{} did not change", file.display());
}

/// A first run that reviews `topic` in a remote repository, with one finding
/// and a reviewed mark, and leaves it on disk.
fn reviewed_remotely(cx: &mut TestAppContext, state: &TempDir, root: &TempDir) {
    let handle = opened(cx, state, root, "Begin the notes");
    review_topic(cx, handle, "Name the topic");
    cx.update_window(handle, |_, window, _| {
        assert!(shows(window, "Findings · 1"), "the finding is written");
    })
    .expect("read the window");
    support::wait_for_file(cx, &state.path().join("state/workspace.json"));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_restored_review_whose_host_is_unreachable_opens_with_its_finding_and_retries(
    cx: &mut TestAppContext,
) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    reviewed_remotely(cx, &state, &root);

    let link = Link::default();
    link.down.store(true, Ordering::SeqCst);
    let mut next = cx.new_app();
    let handle = restart_remote(&mut next, &state, link.connector(root.path()));
    assert!(
        settle_until(&mut next, handle, |window| {
            window.try_find("proofread-repository-retry").is_some()
        }),
        "the history region offers Retry"
    );
    next.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-repository-unusable").unwrap_or_default();
        assert!(said.contains("Can't reach test"), "it says why: {said}");
        let findings = label_of(window, "proofread-resume-findings").unwrap_or_default();
        assert!(
            findings.starts_with("1 finding"),
            "the review's finding is there without its host: {findings:?}"
        );
    })
    .expect("read the window");

    link.down.store(false, Ordering::SeqCst);
    next.update_window(handle, |_, window, cx| {
        window.click("proofread-repository-retry", cx)
    })
    .expect("retry");
    // The failed reopen showed the Findings tab, which stays.
    assert!(
        settle_until(&mut next, handle, |window| {
            window.try_find("proofread-branch-review").is_some()
                && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
                && shows(window, "Findings · 1")
        }),
        "the host is back: the review opens with its finding"
    );
}

#[gpui_kit::test]
fn a_review_saved_while_its_host_was_unreachable_comes_back_once_it_is_reachable(
    cx: &mut TestAppContext,
) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    reviewed_remotely(cx, &state, &root);

    // The next run cannot reach the host, and saves the workspace meanwhile.
    let link = Link::default();
    link.down.store(true, Ordering::SeqCst);
    let mut offline = cx.new_app();
    let handle = restart_remote(&mut offline, &state, link.connector(root.path()));
    assert!(
        settle_until(&mut offline, handle, |window| {
            window.try_find("proofread-repository-unusable").is_some()
        }),
        "the host is unreachable"
    );
    let file = state.path().join("state/workspace.json");
    let before = std::fs::read_to_string(&file).expect("the saved workspace");
    press(&mut offline, handle, "ctrl-b");
    wait_for_change(&mut offline, &file, &before);
    offline.run_until_parked();

    // The run after it reaches the host again.
    let mut online = cx.new_app();
    let (_, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = restart_remote(&mut online, &state, connector);
    assert!(
        settle_until(&mut online, handle, |window| {
            window.try_find("proofread-branch-review").is_some()
                && label_of(window, "proofread-files-coverage").is_some()
        }),
        "the remote review is open again: {}",
        std::fs::read_to_string(&file).unwrap_or_default()
    );
}

#[gpui_kit::test]
fn a_read_after_the_connection_dropped_reconnects_by_itself(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Keep the notes short", "Trim the notes"]);
    let state = TempDir::new().expect("a temporary state folder");
    let link = Link::default();
    let handle = open_remote(
        cx,
        &state,
        Path::new("/remote-only/repo"),
        link.connector(root.path()),
    );
    assert!(
        settle_until(cx, handle, |window| window
            .try_find("proofread-follow-file")
            .is_some()),
        "the commit is read and its file can be followed"
    );
    link.cut();
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-follow-file", cx)
    })
    .expect("follow the file");
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-follow-summary").as_deref()
                == Some("3 commits changed this file · newest first")
        }),
        "the read after the drop is answered on a new connection, without Retry"
    );
    assert!(
        link.opened.load(Ordering::SeqCst) >= 2,
        "a new helper was started"
    );
}

/// Commit each of `files` on a new branch `name` from `main`'s tip, in one
/// commit.
fn branch_with_files(dir: &Path, name: &str, files: &[(&str, &str)]) {
    let repository = git2::Repository::open(dir).expect("the repository");
    let tip = repository
        .head()
        .expect("HEAD")
        .peel_to_commit()
        .expect("main's tip");
    repository.branch(name, &tip, false).expect("the branch");
    let mut builder = repository
        .treebuilder(Some(&tip.tree().expect("main's tree")))
        .expect("a tree builder");
    for (file, text) in files {
        let blob = repository.blob(text.as_bytes()).expect("a blob");
        builder
            .insert(file, blob, git2::FileMode::Blob.into())
            .expect("add the file");
    }
    let tree = repository
        .find_tree(builder.write().expect("write the tree"))
        .expect("the tree");
    let author = tip.author();
    repository
        .commit(
            Some(&format!("refs/heads/{name}")),
            &author,
            &author,
            "Add the files",
            &tree,
            &[&tip],
        )
        .expect("commit on the branch");
}

/// Every visible file row's accessible label.
fn file_rows(window: &gpui_kit::Window) -> Vec<String> {
    window
        .find_all_by_role(gpui_kit::Role::ListItem)
        .iter()
        .filter(|row| row.visible())
        .filter_map(|row| row.label().map(str::to_owned))
        .collect()
}

#[gpui_kit::test]
fn a_file_past_the_helpers_budget_is_read_when_it_is_opened(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    // Each file's text is 14 encoded bytes; the helper keeps 20, so the first
    // file's text comes with the review and the second's does not.
    branch_with_files(
        &root.path().join("repo"),
        "topic",
        &[("a.txt", "a\n"), ("b.txt", "b\n")],
    );
    let state = TempDir::new().expect("a temporary state folder");
    let connector = in_process_with_budget(
        Arc::new(AtomicUsize::new(0)),
        "/remote-only".to_owned(),
        root.path().to_string_lossy().into_owned(),
        20,
    );
    let handle = open_remote(cx, &state, Path::new("/remote-only/repo"), connector);
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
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
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
        }),
        "the branch review lists both files"
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("]", cx);
    })
    .expect("open the second file");
    assert!(
        settle_until(cx, handle, |window| {
            file_rows(window).iter().any(|row| row == "Added: b.txt")
        }),
        "the second file's text is read through the helper when it is opened, but the file \
         list says {:?}",
        cx.update_window(handle, |_, window, _| file_rows(window))
            .expect("read the window")
    );
}

#[gpui_kit::test]
fn a_commit_past_the_helpers_budget_reads_its_later_file_when_it_is_opened(
    cx: &mut TestAppContext,
) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_files(
        &root.path().join("repo"),
        "topic",
        &[("a.txt", "a\n"), ("b.txt", "b\n")],
    );
    let state = TempDir::new().expect("a temporary state folder");
    let connector = in_process_with_budget(
        Arc::new(AtomicUsize::new(0)),
        "/remote-only".to_owned(),
        root.path().to_string_lossy().into_owned(),
        20,
    );
    let handle = open_remote(cx, &state, Path::new("/remote-only/repo"), connector);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
    );
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render the tall window");
    // The newest commit is selected: its two files are listed, the second
    // without its text.
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
        }),
        "the commit lists both files"
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-main-area", cx);
        window.press("]", cx);
    })
    .expect("open the second file");
    // A file with no text to show says why in a banner; one with text has none.
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 2 of 2")
                && label_of(window, "proofread-file-banner/b.txt").is_none()
        }),
        "the second file's text is read through the helper when it is opened, but its banner \
         says {:?}",
        cx.update_window(handle, |_, window, _| (
            label_of(window, "proofread-file-indicator"),
            label_of(window, "proofread-file-banner/b.txt"),
            label_of(window, "proofread-file-banner/a.txt")
        ))
        .expect("read the window")
    );
}

/// A connector that sets its host up before starting the helper, as the ssh
/// connector does when it installs it, and holds the setup open until the
/// test releases it.
struct Installing {
    helper: Arc<dyn Connector>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Connector for Installing {
    fn connect(&self, alias: &Alias) -> Result<Channel, proofread_git::Problem> {
        self.helper.connect(alias)
    }

    fn connect_reporting(
        &self,
        alias: &Alias,
        setup: &proofread_remote_client::Setup<'_>,
    ) -> Result<Channel, proofread_git::Problem> {
        setup.begin();
        self.release
            .lock()
            .expect("the release")
            .recv()
            .expect("the test releases the install");
        self.helper.connect(alias)
    }
}

#[gpui_kit::test]
fn the_history_says_the_host_is_being_set_up_until_the_install_finishes(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Install the helper"]);
    let state = TempDir::new().expect("a temporary state folder");
    let (asked, helper) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let (release, held) = std::sync::mpsc::channel();
    let connector = Arc::new(Installing {
        helper,
        release: std::sync::Mutex::new(held),
    });
    let handle = open_remote(cx, &state, Path::new(&asked), connector);
    assert!(
        settle_until(cx, handle, |window| shows(window, "Setting up test…")),
        "the history region says the host is being set up"
    );
    // Still installing: the status stays, and no history has come.
    for _ in 0..20 {
        assert!(
            !support::settle_within(cx, handle, std::time::Duration::from_millis(10), |window| {
                !shows(window, "Setting up test…") || shows(window, "Install the helper")
            }),
            "the status line stays while the install runs"
        );
    }
    release.send(()).expect("release the install");
    assert!(
        settle_until(cx, handle, |window| {
            shows(window, "Install the helper") && !shows(window, "Setting up test…")
        }),
        "once it is installed, the history replaces the status line"
    );
}

/// A window with nothing open, whose connector counts its connections.
fn nothing_open(
    cx: &mut TestAppContext,
    root: &TempDir,
) -> (AnyWindowHandle, TempDir, Arc<AtomicUsize>) {
    let state = TempDir::new().expect("a temporary state folder");
    let started = Arc::new(AtomicUsize::new(0));
    let (_, connector) = relayed(root.path(), Arc::clone(&started));
    let handle = restart_remote(cx, &state, connector);
    (handle, state, started)
}

fn titlebar_says(window: &gpui_kit::Window, words: &str) -> bool {
    shows(window, words)
}

#[gpui_kit::test]
fn the_remote_form_opens_a_repository_through_the_helper(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Read the notes over ssh"]);
    let (handle, _state, started) = nothing_open(cx, &root);
    click(cx, handle, "proofread-empty-open-remote");
    support::type_into(cx, handle, "proofread-remote-host", "test");
    support::type_into(cx, handle, "proofread-remote-path", "/remote-only/repo");
    click(cx, handle, "proofread-remote-open");
    assert!(
        settle_until(cx, handle, |window| shows(
            window,
            "Read the notes over ssh"
        )),
        "the history is read through the helper"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-remote").is_none(),
            "the form closed"
        );
        assert!(titlebar_says(window, "repo"));
    })
    .expect("read the window");
    assert!(started.load(Ordering::SeqCst) >= 1);
}

/// A save that fails after the remote form's fields were accepted returns the
/// reviewer to the editor itself: the form that asked for the destination must
/// not stay over the words, still opening, with the keyboard away from them.
#[gpui_kit::test]
fn a_failed_save_after_the_remote_form_validated_dismisses_the_form(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    compare_topic(cx, handle);

    // Pause a finding first, so the drafts folder exists and can be obstructed.
    press(cx, handle, "shift-c");
    type_text(cx, handle, "Half a thought");
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-composer").is_none(), "closed")
    })
    .expect("the finding is paused");
    press(cx, handle, "shift-c");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(composer_words(window).as_deref(), Some("Half a thought"));
    })
    .expect("the words are offered again");

    let drafts = state.path().join("state/drafts");
    let aside = state.path().join("drafts-aside");
    std::fs::rename(&drafts, &aside).expect("move the drafts aside");
    std::fs::write(&drafts, b"not a directory").expect("obstruct the drafts");

    // The form's fields are checked here, and the repository on the host is
    // read successfully: only keeping the words can refuse the navigation.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        window.click("proofread-repository-remote", cx);
        window.render_frame(cx);
    })
    .expect("open the remote form");
    support::type_into(cx, handle, "proofread-remote-host", "test");
    support::type_into(cx, handle, "proofread-remote-path", "/remote-only/repo");
    click(cx, handle, "proofread-remote-open");
    assert!(
        settle_until(cx, handle, |window| label_of(
            window,
            "proofread-composer-problem"
        )
        .is_some_and(|words| words.contains("Could not finish saving"))),
        "the editor says why the words could not be kept"
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-remote").is_none(),
            "the form that named the repository does not stay over the editor"
        );
        assert_eq!(composer_words(window).as_deref(), Some("Half a thought"));
        assert!(
            composer_has_keyboard(window),
            "the keyboard is in the words that could not be kept"
        );
        assert!(
            window.try_find("proofread-branch-review").is_some(),
            "the review on screen stayed"
        );
    })
    .expect("the editor and its reason");
}

/// The words in the open finding editor, where the reviewer can change them.
fn composer_words(window: &gpui_kit::Window) -> Option<String> {
    window
        .find_all_by_role(gpui_kit::Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
        .and_then(|input| input.value().map(str::to_owned))
}

/// Whether the keyboard is in the open finding editor.
fn composer_has_keyboard(window: &gpui_kit::Window) -> bool {
    window
        .find_all_by_role(gpui_kit::Role::MultilineTextInput)
        .into_iter()
        .any(|input| input.focused() == Some(true))
}

fn open_typed(cx: &mut TestAppContext, handle: AnyWindowHandle, typed: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("ctrl-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(typed, cx);
    })
    .expect("type the address");
    // The picker hears the typed text before Enter, as with a real keyboard.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .expect("press Enter");
}

#[gpui_kit::test]
fn a_typed_ssh_address_opens_a_remote_repository(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Read the notes over ssh"]);
    let (handle, _state, _started) = nothing_open(cx, &root);
    open_typed(cx, handle, "ssh://test/remote-only/repo");
    assert!(
        settle_until(cx, handle, |window| shows(
            window,
            "Read the notes over ssh"
        )),
        "ssh://… opens remotely"
    );
}

#[gpui_kit::test]
fn a_typed_alias_and_path_opens_a_remote_repository(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes", "Read the notes over ssh"]);
    let (handle, _state, _started) = nothing_open(cx, &root);
    open_typed(cx, handle, "test:/remote-only/repo");
    assert!(
        settle_until(cx, handle, |window| shows(
            window,
            "Read the notes over ssh"
        )),
        "<alias>:/… opens remotely"
    );
}

#[gpui_kit::test]
fn a_bad_alias_or_relative_path_is_refused_and_opens_nothing(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    let (handle, _state, started) = nothing_open(cx, &root);

    // The form.
    for (host, path, said) in [
        ("-oProxyCommand=x", "/remote-only/repo", "starts with `-`"),
        ("test", "remote-only/repo", "not absolute"),
    ] {
        click(cx, handle, "proofread-empty-open-remote");
        support::type_into(cx, handle, "proofread-remote-host", host);
        support::type_into(cx, handle, "proofread-remote-path", path);
        click(cx, handle, "proofread-remote-open");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let problem = label_of(window, "proofread-remote-problem").unwrap_or_default();
            assert!(problem.contains(said), "{host} {path}: {problem}");
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("read the form");
    }

    // The typed field.
    for (typed, said) in [
        ("ssh://-oProxyCommand=x/remote-only/repo", "starts with `-`"),
        ("test:remote-only/repo", "not absolute"),
    ] {
        open_typed(cx, handle, typed);
        assert!(
            settle_until(cx, handle, |window| {
                label_of(window, "proofread-repository-problem")
                    .is_some_and(|problem| problem.contains(said))
            }),
            "{typed} is refused with a message"
        );
        cx.update_window(handle, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .expect("close the picker");
    }
    assert_eq!(started.load(Ordering::SeqCst), 0, "nothing was connected");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-history-empty").is_some());
    })
    .expect("read the window");
}

#[gpui_kit::test]
fn the_empty_state_lists_a_visited_remote_repository_with_its_host(cx: &mut TestAppContext) {
    use proofread_workspace_store::{SavedRepository, SavedWorkspace, WorkspaceStore};
    let root = remote_folder(&["Begin the notes", "Read the notes over ssh"]);
    let state = TempDir::new().expect("a temporary state folder");
    WorkspaceStore::at(state.path().join("state/workspace.json"))
        .save(&SavedWorkspace::new(
            vec![
                SavedRepository::new(
                    "ssh://test/remote-only/repo/.git",
                    "repo",
                    "/remote-only/repo",
                )
                .on_host("test"),
            ],
            None,
            None,
        ))
        .expect("write the workspace state");
    let (_, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = restart_remote(cx, &state, connector);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let row = window.find("proofread-empty-visited/ssh://test/remote-only/repo");
        assert_eq!(
            row.label(),
            Some("Open repo · test · ssh://test/remote-only/repo")
        );
        window.click("proofread-empty-visited/ssh://test/remote-only/repo", cx);
    })
    .expect("choose the visited row");
    assert!(
        settle_until(cx, handle, |window| shows(
            window,
            "Read the notes over ssh"
        )),
        "the visited row reopens it"
    );
}

/// A connector whose install starts and then ends without an answer, as a
/// panic on the open thread does.
struct Abandoning;

impl Connector for Abandoning {
    fn connect(&self, _: &Alias) -> Result<Channel, proofread_git::Problem> {
        unreachable!("the open reports its setup")
    }

    fn connect_reporting(
        &self,
        _: &Alias,
        setup: &proofread_remote_client::Setup<'_>,
    ) -> Result<Channel, proofread_git::Problem> {
        setup.begin();
        // Long enough for the window to show the status first.
        std::thread::sleep(std::time::Duration::from_millis(300));
        panic!("the install ended without an answer");
    }
}

#[gpui_kit::test]
fn a_failed_install_clears_the_status_line(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    let state = TempDir::new().expect("a temporary state folder");
    let (asked, _) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = open_remote(cx, &state, Path::new(&asked), Arc::new(Abandoning));
    assert!(
        settle_until(cx, handle, |window| shows(window, "Setting up test…")),
        "the status line shows while the install runs"
    );
    assert!(
        settle_until(cx, handle, |window| !shows(window, "Setting up test…")),
        "the status line clears once the open thread has ended"
    );
}

/// A connector to the helper reading `root` with a content `budget`, as
/// [`in_process_with_budget`], whose connection ends as a dropped link does
/// when a side read's answer arrives while `drop_sides` is set.
fn dropping_side_reads(
    root: &Path,
    budget: usize,
    drop_sides: Arc<std::sync::atomic::AtomicBool>,
) -> Arc<dyn Connector> {
    /// The app's end of the answers, which ends at a side's answer.
    struct Dropping {
        lines: std::io::BufReader<std::io::PipeReader>,
        pending: Vec<u8>,
        drop_sides: Arc<std::sync::atomic::AtomicBool>,
        ended: bool,
    }
    impl std::io::Read for Dropping {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            use std::io::BufRead as _;
            if self.pending.is_empty() && !self.ended {
                let mut line = String::new();
                if self.lines.read_line(&mut line)? == 0 {
                    return Ok(0);
                }
                if line.contains("\"Side\"") && self.drop_sides.load(Ordering::SeqCst) {
                    self.ended = true;
                } else {
                    self.pending = line.into_bytes();
                }
            }
            if self.ended {
                return Ok(0);
            }
            let taken = buffer.len().min(self.pending.len());
            buffer[..taken].copy_from_slice(&self.pending[..taken]);
            self.pending.drain(..taken);
            Ok(taken)
        }
    }
    let real = root.to_string_lossy().into_owned();
    Arc::new(move |_: &Alias| {
        let (answers, requests) = relayed_helper("/remote-only", &real, budget)?;
        let answers = Dropping {
            lines: std::io::BufReader::new(answers),
            pending: Vec::new(),
            drop_sides: Arc::clone(&drop_sides),
            ended: false,
        };
        Ok(Channel::new(answers, requests))
    })
}

#[gpui_kit::test]
fn a_side_that_cannot_be_read_says_why_and_is_read_on_retry(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_files(
        &root.path().join("repo"),
        "topic",
        &[("a.txt", "a\n"), ("b.txt", "b\n")],
    );
    let state = TempDir::new().expect("a temporary state folder");
    let drop_sides = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let connector = dropping_side_reads(root.path(), 20, Arc::clone(&drop_sides));
    let handle = open_remote(cx, &state, Path::new("/remote-only/repo"), connector);
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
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
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
        }),
        "the branch review lists both files"
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("]", cx);
    })
    .expect("open the second file");
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-file-retry/b.txt").is_some()
        }),
        "a side whose read failed offers Retry where its content would be"
    );
    cx.update_window(handle, |_, window, _| {
        let said = label_of(window, "proofread-file-reading/b.txt").unwrap_or_default();
        assert!(
            said.contains("test"),
            "it says why, naming the host: {said}"
        );
    })
    .expect("read the window");

    drop_sides.store(false, Ordering::SeqCst);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-file-retry/b.txt", cx)
    })
    .expect("retry");
    assert!(
        settle_until(cx, handle, |window| {
            file_rows(window).iter().any(|row| row == "Added: b.txt")
                && window.try_find("proofread-file-retry/b.txt").is_none()
        }),
        "Retry reads the side again: {:?}",
        cx.update_window(handle, |_, window, _| file_rows(window))
            .expect("read the window")
    );
}

/// Compare `main` with `feature` through the target picker, and wait for its
/// one file.
fn compare_with(cx: &mut TestAppContext, handle: AnyWindowHandle, feature: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
    let feature: &'static str =
        Box::leak(format!("proofread-branch-feature/refs/heads/{feature}").into_boxed_str());
    for row in ["proofread-branch-target/refs/heads/main", feature] {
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
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 1")
        }),
        "the branch review shows the feature's one file"
    );
}

#[gpui_kit::test]
fn a_remote_review_reopened_from_the_picker_while_its_host_is_down_comes_back_next_run(
    cx: &mut TestAppContext,
) {
    let root = remote_folder(&["Begin the notes"]);
    branch_with_commit(&root.path().join("repo"), "topic", "topic.txt", "topic\n");
    branch_with_commit(&root.path().join("repo"), "extra", "extra.txt", "extra\n");
    let state = TempDir::new().expect("a temporary state folder");
    let link = Link::default();
    let handle = open_remote(
        cx,
        &state,
        Path::new("/remote-only/repo"),
        link.connector(root.path()),
    );
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    review_topic(cx, handle, "Name the topic");
    compare_with(cx, handle, "extra");

    // The host goes away, and the reviewer goes back to the first review.
    link.down.store(true, Ordering::SeqCst);
    link.cut();
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        support::click_review_row(window, cx, "topic into main · ");
    })
    .expect("choose the first review");
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-repository-unusable").is_some()
        }),
        "the host is unreachable"
    );
    let file = state.path().join("state/workspace.json");
    let before = std::fs::read_to_string(&file).expect("the saved workspace");
    press(cx, handle, "ctrl-b");
    wait_for_change(cx, &file, &before);
    cx.run_until_parked();
    let saved = std::fs::read_to_string(&file).expect("the saved workspace");
    assert_ne!(
        saved, before,
        "the workspace was written while the host was down"
    );

    let mut online = cx.new_app();
    let (_, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let handle = restart_remote(&mut online, &state, connector);
    assert!(
        settle_until(&mut online, handle, |window| {
            window.try_find("proofread-branch-review").is_some() && shows(window, "Findings · 1")
        }),
        "the review chosen while the host was down is open again: {saved}"
    );
}

#[gpui_kit::test]
fn every_repository_that_cannot_be_opened_is_said_the_same_way(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    let (handle, _state, _started) = nothing_open(cx, &root);
    click(cx, handle, "proofread-empty-open-remote");
    support::type_into(cx, handle, "proofread-remote-host", "test");
    support::type_into(cx, handle, "proofread-remote-path", "remote-only/repo");
    click(cx, handle, "proofread-remote-open");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let problem = label_of(window, "proofread-remote-problem").unwrap_or_default();
        assert!(
            problem.starts_with("The repository could not be opened: "),
            "the form: {problem}"
        );
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .expect("read the form");
    open_typed(cx, handle, "test:remote-only/repo");
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-repository-problem").is_some_and(|problem| {
                problem.starts_with("test:remote-only/repo could not be opened: ")
            })
        }),
        "the typed field: {:?}",
        cx.update_window(handle, |_, window, _| label_of(
            window,
            "proofread-repository-problem"
        ))
        .expect("read the window")
    );

    // A remote repository saved by one run, and restored by the next while
    // its host is down.
    let state = TempDir::new().expect("a temporary state folder");
    let mut online = cx.new_app();
    opened(&mut online, &state, &root, "Begin the notes");
    support::wait_for_file(&mut online, &state.path().join("state/workspace.json"));
    online.run_until_parked();
    let link = Link::default();
    link.down.store(true, Ordering::SeqCst);
    let mut offline = cx.new_app();
    let handle = restart_remote(&mut offline, &state, link.connector(root.path()));
    assert!(
        settle_until(&mut offline, handle, |window| {
            label_of(window, "proofread-repository-unusable").is_some_and(|said| {
                said.starts_with(
                    "ssh://test/remote-only/repo could not be opened: Can't reach test",
                )
            })
        }),
        "the history: {:?}",
        offline
            .update_window(handle, |_, window, _| label_of(
                window,
                "proofread-repository-unusable"
            ))
            .expect("read the window")
    );
}

/// Press the control named `name` that is drawn, as a pointer does.
fn click_named(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let control = support::find_all_by_name(window, name)
            .into_iter()
            .find(|element| element.visible())
            .unwrap_or_else(|| panic!("{name} is drawn"));
        // The diff names each file's controls alike, under the file's own
        // element: the control is pressed within it.
        let path = control.path().to_vec();
        let id = path.last().expect("an identified control").clone();
        let file = path
            .iter()
            .rev()
            .find(|part| matches!(part, gpui_kit::ElementId::NamedInteger(name, _) if name == "diff-file"))
            .expect("a control of one file")
            .clone();
        window.within(file).click(id, cx);
        window.render_frame(cx);
    })
    .expect("press the control");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_side_read_later_arrives_where_the_reviewer_is_without_reopening_what_was_collapsed(
    cx: &mut TestAppContext,
) {
    let root = remote_folder(&["Begin the notes"]);
    // Each file's text is 14 encoded bytes; the helper keeps 30, so the third
    // file's text is read later.
    branch_with_files(
        &root.path().join("repo"),
        "topic",
        &[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")],
    );
    let state = TempDir::new().expect("a temporary state folder");
    let drop_sides = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let connector = dropping_side_reads(root.path(), 30, Arc::clone(&drop_sides));
    let handle = open_remote(cx, &state, Path::new("/remote-only/repo"), connector);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
    );
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    compare_with_files(cx, handle);
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-file-retry/c.txt").is_some()
                && shows(window, "Collapse b.txt")
        }),
        "the third file could not be read yet, and the second is open"
    );
    click_named(cx, handle, "Collapse b.txt");
    assert!(
        settle_until(cx, handle, |window| shows(window, "Expand b.txt")),
        "the second file is collapsed"
    );
    drop_sides.store(false, Ordering::SeqCst);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-file-retry/c.txt", cx)
    })
    .expect("retry");
    assert!(
        settle_until(cx, handle, |window| {
            file_rows(window).iter().any(|row| row == "Added: c.txt")
        }),
        "the third file's text arrives"
    );
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            shows(window, "Expand b.txt"),
            "what the reviewer collapsed stays collapsed when a side arrives"
        );
    })
    .expect("read the window");
}

/// Compare `main` with `topic` through the target picker, and wait for its
/// three files.
fn compare_with_files(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("open the target picker");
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
            label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 3")
        }),
        "the branch review lists the three files"
    );
}

/// A second commit on `branch`, adding `file`.
fn extend_branch(dir: &Path, branch: &str, file: &str, text: &str) {
    let repository = git2::Repository::open(dir).expect("the repository");
    let reference = format!("refs/heads/{branch}");
    let tip = repository
        .find_reference(&reference)
        .and_then(|reference| reference.peel_to_commit())
        .expect("the branch's tip");
    let blob = repository.blob(text.as_bytes()).expect("a blob");
    let mut builder = repository
        .treebuilder(Some(&tip.tree().expect("the tree")))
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
            Some(&reference),
            &author,
            &author,
            &format!("Add {file}"),
            &tree,
            &[&tip],
        )
        .expect("commit on the branch");
}

#[gpui_kit::test]
fn a_remote_branch_review_is_updated_when_the_feature_moves_on_the_host(cx: &mut TestAppContext) {
    let root = remote_folder(&["Begin the notes"]);
    let repo = root.path().join("repo");
    branch_with_commit(&repo, "topic", "topic.txt", "topic\n");
    let state = TempDir::new().expect("a temporary state folder");
    let handle = opened(cx, &state, &root, "Begin the notes");
    compare_topic(cx, handle);

    // The feature moves on the host; the review notices at its next check.
    extend_branch(&repo, "topic", "more.txt", "more\n");
    let noticed = settle_until_clock(cx, handle, |window| {
        window.try_find("proofread-revision-notice").is_some()
    });
    assert!(noticed, "the helper's tips show the feature moved");
    click(cx, handle, "proofread-revision-update");
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-file-indicator")
                .is_some_and(|label| label.ends_with("of 2"))
                && window.try_find("proofread-revision-notice").is_none()
        }),
        "the review now holds both files"
    );
}

/// [`settle_until`], moving the clock on each turn: the revision check is a
/// timer, and the helper's answer to it comes from another thread.
fn settle_until_clock(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&gpui_kit::Window) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        if settle_until_for(cx, handle, std::time::Duration::from_millis(300), &mut done) {
            return true;
        }
    }
    false
}

fn settle_until_for(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    within: std::time::Duration,
    done: &mut impl FnMut(&gpui_kit::Window) -> bool,
) -> bool {
    support::settle_within(cx, handle, within, done)
}

#[gpui_kit::test]
fn the_handoff_of_a_remote_review_names_the_hosts_origin_and_revisions(cx: &mut TestAppContext) {
    use crate::support::plugins::{begin_handoff, preview_of};

    let root = remote_folder(&["Begin the notes"]);
    let repo = root.path().join("repo");
    branch_with_commit(&repo, "topic", "topic.txt", "topic\n");
    git2::Repository::open(&repo)
        .expect("the repository")
        .remote("origin", "https://example.com/ada/project.git")
        .expect("an origin");
    let tips = {
        let repository = git2::Repository::open(&repo).expect("the repository");
        let tip = |name: &str| {
            repository
                .revparse_single(name)
                .expect("a branch")
                .id()
                .to_string()
        };
        (tip("main"), tip("topic"))
    };
    let state = TempDir::new().expect("a temporary state folder");
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"))
            .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"));
    let (asked, connector) = relayed(root.path(), Arc::new(AtomicUsize::new(0)));
    let (handle, _) = open_remote_with(cx, sources, &state, Path::new(&asked), connector);
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the history is read through the helper"
    );
    compare_topic(cx, handle);
    support::plugins::write_line(cx, handle, "A remote finding.");
    begin_handoff(cx, handle);
    let wanted = [
        "`origin`: `https://example.com/ada/project.git`".to_owned(),
        format!("`main` at `{}`", tips.0),
        format!("`topic` at `{}`", tips.1),
        "A remote finding.".to_owned(),
    ];
    assert!(
        settle_until(cx, handle, |window| {
            let text = preview_of(window);
            wanted.iter().all(|part| text.contains(part))
        }),
        "the handoff holds the remotes the helper read and the exact revisions"
    );
    let text = cx
        .update_window(handle, |_, window, _| preview_of(window))
        .expect("the preview");
    assert!(
        !text.contains(root.path().to_string_lossy().as_ref()),
        "no path of the host's disk: {text}"
    );
}
