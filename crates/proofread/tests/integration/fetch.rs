use crate::support;
use crate::support::plugins::{click, press};

use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};
// For the helper, which Windows does not stand in for.
#[cfg(unix)]
use proofread::{RemoteLocation, RepositoryLocation};
#[cfg(unix)]
use proofread_remote_client::{Alias, Channel, Connector};
use tempfile::TempDir;

fn signature(seconds: i64) -> git2::Signature<'static> {
    git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(seconds, 0),
    )
    .expect("a signature")
}

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn init_bare(dir: &Path, branch: &str, file: &str, text: &str) -> git2::Oid {
    let repo = git2::Repository::init_bare(dir).expect("a bare repository");
    let blob = repo.blob(text.as_bytes()).expect("a blob");
    let mut builder = repo.treebuilder(None).expect("a tree builder");
    builder
        .insert(file, blob, git2::FileMode::Blob.into())
        .expect("insert file");
    let tree = repo
        .find_tree(builder.write().expect("write tree"))
        .expect("tree");
    let oid = repo
        .commit(
            Some(&format!("refs/heads/{branch}")),
            &signature(1_700_000_000),
            &signature(1_700_000_000),
            "Begin the notes",
            &tree,
            &[],
        )
        .expect("commit");
    repo.set_head(&format!("refs/heads/{branch}"))
        .expect("set head");
    oid
}

fn commit_on_bare(
    dir: &Path,
    branch: &str,
    file: &str,
    text: &str,
    message: &str,
    seconds: i64,
) -> git2::Oid {
    let repo = git2::Repository::open_bare(dir).expect("open bare");
    let parent = repo
        .find_reference(&format!("refs/heads/{branch}"))
        .and_then(|reference| reference.peel_to_commit())
        .ok();
    let parent_tree = parent.as_ref().and_then(|commit| commit.tree().ok());
    let mut builder = repo
        .treebuilder(parent_tree.as_ref())
        .expect("tree builder");
    let blob = repo.blob(text.as_bytes()).expect("blob");
    builder
        .insert(file, blob, git2::FileMode::Blob.into())
        .expect("insert");
    let tree = repo
        .find_tree(builder.write().expect("write tree"))
        .expect("tree");
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    repo.commit(
        Some(&format!("refs/heads/{branch}")),
        &signature(seconds),
        &signature(seconds),
        message,
        &tree,
        &parents,
    )
    .expect("commit")
}

fn clone_bare(remote: &Path, destination: &Path) {
    let status = Command::new("git")
        .args(["clone", &file_url(remote)])
        .arg(destination)
        .status()
        .expect("run git clone");
    assert!(status.success(), "git clone succeeds");
}

fn open_local(cx: &mut TestAppContext, state: &TempDir, path: &Path) -> AnyWindowHandle {
    cx.update(proofread::init);
    cx.executor().allow_parking();
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let store = Some(proofread::StateStore::at(
        state.path().join("state/workspace.json"),
    ));
    let (handle, _) = support::open_app(
        cx,
        support::Entry::Repository(sources, store, path.to_path_buf()),
    );
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the local history is read"
    );
    handle
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    done: impl FnMut(&gpui_kit::Window) -> bool,
) -> bool {
    support::settle_within(cx, handle, Duration::from_secs(30), done)
}

fn shows(window: &gpui_kit::Window, name: &str) -> bool {
    !support::find_all_by_name(window, name).is_empty()
}

fn label_of(window: &gpui_kit::Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

#[cfg(unix)]
fn relayed_helper(
    asked: &str,
    real: &str,
) -> Result<(std::io::PipeReader, std::io::PipeWriter), proofread_git::Problem> {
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
    std::thread::spawn(move || proofread_remote::serve(helper_input, helper_output));
    relay(relay_input, relay_output, asked.to_owned(), real.to_owned());
    relay(
        answers_input,
        answers_output,
        real.to_owned(),
        asked.to_owned(),
    );
    Ok((app_input, app_output))
}

#[gpui_kit::test]
fn ctrl_r_fetches_new_commits_and_dismisses_notice(cx: &mut TestAppContext) {
    let origin = TempDir::new().expect("origin");
    let local = TempDir::new().expect("local");
    let state = TempDir::new().expect("state");
    init_bare(origin.path(), "main", "notes.txt", "one\n");
    let work = local.path().join("repo");
    clone_bare(origin.path(), &work);

    let handle = open_local(cx, &state, &work);
    commit_on_bare(
        origin.path(),
        "main",
        "notes.txt",
        "two\n",
        "Upstream update",
        1_700_000_060,
    );

    press(cx, handle, "secondary-r");
    assert!(
        settle_until(cx, handle, |window| {
            shows(window, "Upstream update")
                && label_of(window, "proofread-fetch-notice")
                    .is_some_and(|label| label.contains("1 updated"))
        }),
        "Ctrl+R fetches new commits and announces the update"
    );

    click(cx, handle, "proofread-fetch-dismiss");
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-fetch-notice").is_none()
        }),
        "dismissing clears the fetch notice"
    );

    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "fetch remotes");
        window.render_frame(cx);
    })
    .expect("run Fetch remotes from palette");
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-fetch-notice")
                .is_some_and(|label| label.contains("already up to date"))
        }),
        "second fetch reports already up to date"
    );
}

#[gpui_kit::test]
fn sidebar_fetch_and_per_remote_fetch_work(cx: &mut TestAppContext) {
    let origin = TempDir::new().expect("origin");
    let upstream = TempDir::new().expect("upstream");
    let local = TempDir::new().expect("local");
    let state = TempDir::new().expect("state");
    init_bare(origin.path(), "main", "a.txt", "one\n");
    init_bare(upstream.path(), "main", "b.txt", "up\n");
    let work = local.path().join("repo");
    clone_bare(origin.path(), &work);
    git2::Repository::open(&work)
        .expect("open repo")
        .remote("upstream", &file_url(upstream.path()))
        .expect("add upstream");

    let handle = open_local(cx, &state, &work);
    cx.update_window(handle, |_, window, cx| support::show_sidebar(window, cx))
        .expect("show sidebar");

    commit_on_bare(
        origin.path(),
        "main",
        "a.txt",
        "two\n",
        "Origin commit",
        1_700_000_060,
    );
    commit_on_bare(
        upstream.path(),
        "main",
        "b.txt",
        "up2\n",
        "Upstream commit",
        1_700_000_060,
    );

    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-sidebar-remote/origin").is_some()
                && window
                    .try_find("proofread-sidebar-remote/upstream")
                    .is_some()
        }),
        "configured remotes appear even before upstream has been fetched"
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.hover("proofread-sidebar-remote/origin", cx);
        window.render_frame(cx);
        window.click("proofread-sidebar-fetch-remote/origin", cx);
        window.render_frame(cx);
    })
    .expect("fetch only origin");

    assert!(
        settle_until(cx, handle, |window| {
            shows(window, "Origin commit")
                && label_of(window, "proofread-fetch-notice")
                    .is_some_and(|label| label.contains("Fetched origin"))
        }),
        "per-remote fetch updates origin"
    );
    let repo = git2::Repository::open(&work).expect("open repo");
    assert!(
        repo.find_reference("refs/remotes/upstream/main").is_err(),
        "upstream was not fetched"
    );

    click(cx, handle, "proofread-sidebar-fetch");
    assert!(
        settle_until(cx, handle, |window| {
            shows(window, "Upstream commit")
                && label_of(window, "proofread-fetch-notice")
                    .is_some_and(|label| label.contains("Fetched 2 remotes"))
        }),
        "sidebar Remotes heading button fetches all remotes"
    );
}

#[gpui_kit::test]
fn fetch_refuses_repository_without_remotes(cx: &mut TestAppContext) {
    let local = TempDir::new().expect("local");
    let state = TempDir::new().expect("state");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repo = git2::Repository::init_opts(local.path(), &options).expect("init");
    let blob = repo.blob(b"hello\n").expect("blob");
    let mut builder = repo.treebuilder(None).expect("tree builder");
    builder
        .insert("notes.txt", blob, git2::FileMode::Blob.into())
        .expect("insert");
    let tree = repo
        .find_tree(builder.write().expect("write tree"))
        .expect("tree");
    repo.commit(
        Some("HEAD"),
        &signature(1_700_000_000),
        &signature(1_700_000_000),
        "Begin the notes",
        &tree,
        &[],
    )
    .expect("commit");

    let handle = open_local(cx, &state, local.path());
    press(cx, handle, "secondary-r");
    assert!(
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-fetch-notice")
                .is_some_and(|label| label.contains("no remotes"))
        }),
        "fetching with no remotes shows a refusal notice"
    );
}

#[gpui_kit::test]
fn fetching_a_branch_review_surfaces_update_immediately(cx: &mut TestAppContext) {
    let origin = TempDir::new().expect("origin");
    let local = TempDir::new().expect("local");
    let state = TempDir::new().expect("state");
    let base = init_bare(origin.path(), "main", "notes.txt", "one\n");
    let bare = git2::Repository::open_bare(origin.path()).expect("open bare");
    let base_commit = bare.find_commit(base).expect("base commit");
    bare.branch("topic", &base_commit, false)
        .expect("branch topic from main");
    let topic_first = commit_on_bare(
        origin.path(),
        "topic",
        "topic.txt",
        "topic\n",
        "Start topic",
        1_700_000_060,
    );
    assert_ne!(base, topic_first);

    let work = local.path().join("repo");
    clone_bare(origin.path(), &work);
    let handle = open_local(cx, &state, &work);

    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx);
        window.render_frame(cx);
    })
    .expect("start branch comparison");
    for row in [
        "proofread-branch-target/refs/heads/main",
        "proofread-branch-feature/refs/remotes/origin/topic",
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
            window.try_find("proofread-branch-title").is_some()
        }),
        "branch review is open"
    );

    commit_on_bare(
        origin.path(),
        "topic",
        "more.txt",
        "more\n",
        "More topic work",
        1_700_000_120,
    );
    press(cx, handle, "secondary-r");
    assert!(
        settle_until(cx, handle, |window| {
            window.try_find("proofread-revision-notice").is_some()
        }),
        "fetch triggers an immediate revision check without waiting for the timer"
    );
}

// The helper's stand-in rewrites a host's paths as text, as in remote_repository.
#[cfg(unix)]
#[gpui_kit::test]
fn remote_repository_fetches_through_the_helper(cx: &mut TestAppContext) {
    let origin = TempDir::new().expect("origin");
    let root = TempDir::new().expect("remote root");
    let state = TempDir::new().expect("state");
    init_bare(origin.path(), "main", "notes.txt", "one\n");
    let repo_path = root.path().join("repo");
    clone_bare(origin.path(), &repo_path);

    let real = root.path().to_string_lossy().into_owned();
    let connector: Arc<dyn Connector> = Arc::new(move |_: &Alias| {
        let (input, output) = relayed_helper("/remote-only", &real)?;
        Ok(Channel::new(input, output))
    });

    cx.update(proofread::init);
    cx.executor().allow_parking();
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let store = Some(proofread::StateStore::at(
        state.path().join("state/workspace.json"),
    ));
    let remote = RemoteLocation::parse("ssh://test/remote-only/repo")
        .expect("parse remote")
        .expect("remote location");
    let opening = cx.update(|cx| {
        proofread::open_with_location(
            sources,
            store,
            RepositoryLocation::Remote(remote),
            connector,
            cx,
        )
    });
    let (handle, _) = support::settle_opening(cx, opening);
    assert!(
        settle_until(cx, handle, |window| shows(window, "Begin the notes")),
        "the remote history is read through the helper"
    );

    commit_on_bare(
        origin.path(),
        "main",
        "notes.txt",
        "remote two\n",
        "Remote upstream commit",
        1_700_000_060,
    );

    press(cx, handle, "secondary-r");
    assert!(
        settle_until(cx, handle, |window| {
            shows(window, "Remote upstream commit")
                && label_of(window, "proofread-fetch-notice")
                    .is_some_and(|label| label.contains("1 updated"))
        }),
        "Ctrl+R fetches through the remote helper and refreshes the history"
    );
}
