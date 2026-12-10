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

/// A connector whose helper reads `real`, and the path the window asks for
/// instead, which exists nowhere on this disk.
fn relayed(real: &Path, started: Arc<AtomicUsize>) -> (String, Arc<dyn Connector>) {
    let asked = "/remote-only/repo".to_owned();
    let connector = in_process(started, asked.clone(), real.to_string_lossy().into_owned());
    (asked, connector)
}

/// Open the window on `ssh://test<path>`, as `proofread ssh://test/…` does.
fn open_remote(
    cx: &mut TestAppContext,
    state: &TempDir,
    path: &Path,
    connector: Arc<dyn Connector>,
) -> AnyWindowHandle {
    cx.update(proofread::init);
    let address = format!("ssh://test{}", path.display());
    let remote = RemoteLocation::parse(&address)
        .expect("a remote address")
        .expect("a usable remote address");
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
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
    support::settle_opening(cx, opening).0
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
    let repo = TempDir::new().expect("a temporary repository");
    repository(
        repo.path(),
        &[
            "Begin the notes",
            "Keep the notes short",
            "Read the notes over ssh",
        ],
    );
    let state = TempDir::new().expect("a temporary state folder");
    let started = Arc::new(AtomicUsize::new(0));
    let (asked, connector) = relayed(repo.path(), Arc::clone(&started));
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
    // Only the open and the history go to the helper yet: the commit the
    // window selects is not read from this disk, and says why.
    let refused = settle_until(cx, handle, |window| {
        shows(window, "This is not available for remote repositories yet.")
    });
    assert!(refused, "a read the helper does not answer yet says so");
}

#[gpui_kit::test]
fn a_remote_repository_is_not_saved_under_its_bare_path(cx: &mut TestAppContext) {
    let repo = TempDir::new().expect("a temporary repository");
    repository(repo.path(), &["Begin the notes"]);
    let state = TempDir::new().expect("a temporary state folder");
    let (asked, connector) = relayed(repo.path(), Arc::new(AtomicUsize::new(0)));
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
    for path in [repo.path().to_string_lossy(), asked.as_str().into()] {
        assert!(
            !saved.contains(path.as_ref()),
            "a path on another host would reopen as a local one: {saved}"
        );
    }
}
