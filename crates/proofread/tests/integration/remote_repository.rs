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

/// The helper on a thread, through two pipes: what ssh would carry.
fn in_process() -> Arc<dyn Connector> {
    Arc::new(|_: &Alias| {
        let pipe = |error: std::io::Error| proofread_git::Problem::new(error.to_string());
        let (helper_input, app_output) = std::io::pipe().map_err(pipe)?;
        let (app_input, helper_output) = std::io::pipe().map_err(pipe)?;
        std::thread::spawn(move || proofread_remote::serve(helper_input, helper_output));
        Ok(Channel::new(app_input, app_output))
    })
}

/// Open the window on `ssh://test<path>`, as `proofread ssh://test/…` does.
fn open_remote(cx: &mut TestAppContext, state: &TempDir, path: &Path) -> AnyWindowHandle {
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
            in_process(),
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
    let handle = open_remote(cx, &state, repo.path());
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
        "the history lists every commit read through the helper"
    );
    // Only the open and the history go to the helper yet: the commit the
    // window selects is not read from this disk, and says why.
    let refused = settle_until(cx, handle, |window| {
        shows(window, "This is not available for remote repositories yet.")
    });
    assert!(refused, "a read the helper does not answer yet says so");
}
