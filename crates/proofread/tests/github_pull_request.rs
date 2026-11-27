//! UI integration tests: open a GitHub pull request by its URL, with no local
//! clone, through the real bundled GitHub plugin.
//!
//! The plugin is the one the repository ships under `plugins/`, loaded as the
//! bundled directory exactly as an installed application loads it. Its API base
//! is pointed at a controlled local endpoint that behaves like GitHub, and the
//! tests inspect what that endpoint actually received: which requests were
//! made, and whether an account credential accompanied them.

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

mod support;

use support::github::{GitHub, PrFile, PullRequest};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";

const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: Some("Opens a pull request without a clone.\n\nIt reads the files over the API."),
        base_ref: "main",
        base_sha: BASE_SHA,
        head_ref: "pr-reader",
        head_sha: HEAD_SHA,
        merge_base_sha: MERGE_BASE_SHA,
        files: vec![
            PrFile {
                path: "src/lib.rs",
                previous: None,
                status: "modified",
                old: Some("fn one() {}\n"),
                new: Some("fn one() {}\nfn two_reader() {}\n"),
            },
            PrFile {
                path: "docs/notes.md",
                previous: None,
                status: "added",
                old: None,
                new: Some("# Reader notes\n"),
            },
        ],
    }
}

/// Temporary plugin and data directories, with the repository's own bundled
/// plugins as the bundled directory.
struct Environment {
    directory: tempfile::TempDir,
    api: String,
}

impl Environment {
    fn new(api: String) -> Self {
        Self {
            directory: tempfile::tempdir().expect("temporary directory"),
            api,
        }
    }

    fn sources(&self) -> ExtensionSources {
        let root: &Path = self.directory.path();
        ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(bundled_plugins())
            .with_forge_api_base("github", self.api.clone())
    }
}

fn bundled_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn open(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    let (handle, view) = cx
        .update(|cx| proofread::open_with(environment.sources(), cx))
        .expect("open the production Proofread window");
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (handle, view)
}

/// Run queued work and frames until `done` observes the expected state.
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
    panic!("the workspace did not reach the expected state");
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    window
        .find_all_by_label(label)
        .iter()
        .any(|element| element.visible())
}

/// Open the "Open pull request" dialog and submit `url` with the keyboard.
fn open_pull_request(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, url: &str) {
    window.press("ctrl-shift-p", cx);
    window.render_frame(cx);
    window.input(url, cx);
    window.press("enter", cx);
    window.render_frame(cx);
}

#[gpui_kit::test]
fn a_public_pull_request_opens_by_url_without_an_account(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);

    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL);
        let loading = window.find("proofread-forge-loading");
        assert_eq!(loading.role(), Some(Role::Status));
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-review-title").is_some()
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-review-title").label(),
            Some("Add the pull request reader")
        );
        assert_eq!(
            window.find("proofread-review-description").label(),
            Some("Opens a pull request without a clone.\n\nIt reads the files over the API.")
        );
        assert_eq!(
            window.find("proofread-review-revision/base").label(),
            Some(format!("Base main · {BASE_SHA}").as_str())
        );
        assert_eq!(
            window.find("proofread-review-revision/head").label(),
            Some(format!("Head pr-reader · {HEAD_SHA}").as_str())
        );
        assert_eq!(
            window.find("proofread-review-revision/merge-base").label(),
            Some(format!("Merge base main · {MERGE_BASE_SHA}").as_str())
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 2")
        );
        assert!(visible_label(window, "Collapse src/lib.rs"));
        assert!(visible_label(window, "Collapse docs/notes.md"));
        assert!(visible_label(window, "fn two_reader() {}"));
        assert!(visible_label(window, "# Reader notes"));
    })
    .unwrap();

    let received = github.received();
    assert!(
        received.iter().all(|request| request.method == "GET"),
        "opening a pull request only reads: {received:?}"
    );
    assert!(
        received
            .iter()
            .any(|request| request.target == "/repos/octo/proofread/pulls/12"),
        "the pull request itself was requested: {received:?}"
    );
    assert!(
        received
            .iter()
            .all(|request| request.authorization.is_none()),
        "no account is connected, so no credential is sent: {received:?}"
    );
}
