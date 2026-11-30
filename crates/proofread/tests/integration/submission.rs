//! UI integration tests: submit the selected findings and a verdict to a GitHub
//! pull request, through the real bundled GitHub plugin and a controlled local
//! endpoint.
//!
//! The tests drive the real window with physical keys and pointer, and assert
//! what the endpoint actually received: which requests, with which bodies. The
//! endpoint is the only thing standing in for GitHub; nothing here can reach
//! github.com.

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

use crate::support;

use support::github::{GitHub, PrFile, PullRequest, ReplyBehavior};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";
const NEWER_HEAD_SHA: &str = "1234567890abcdef1234567890abcdef12345678";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";
const REVIEWS_PATH: &str = "/repos/octo/proofread/pulls/12/reviews";

const FIRST: &str = "FIRST: why are there two readers here?";
const SECOND: &str = "SECOND: this note needs an owner.";

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: Some("Opens a pull request without a clone."),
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

/// The pull request after someone pushed to it: another head, and the library
/// grew a line above the one that was read.
fn pushed_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.head_sha = NEWER_HEAD_SHA;
    pull.files[0].new = Some("fn zero() {}\nfn one() {}\nfn two_reader() {}\n");
    pull
}

/// A pull request after a push that rewrote the line that was read.
fn rewritten_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.head_sha = NEWER_HEAD_SHA;
    pull.files[0].new = Some("fn one() {}\nfn a_different_reader() {}\n");
    pull
}

struct Environment {
    directory: tempfile::TempDir,
    api: String,
    bundled: Option<PathBuf>,
}

impl Environment {
    fn new(api: String) -> Self {
        Self {
            directory: tempfile::tempdir().expect("temporary directory"),
            api,
            bundled: None,
        }
    }

    /// Bundle a copy of the repository's plugins whose GitHub provider
    /// declares `operations`, as a provider that does less would.
    fn with_github_operations(mut self, operations: &str) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        let main = bundled.join("github/main.js");
        let source = std::fs::read_to_string(&main).expect("the plugin source");
        let declared = "operations: [\"list\", \"open\", \"threads\", \"reply\", \"revisions\", \"commits\", \"submit\"],";
        assert!(
            source.contains(declared),
            "the plugin declares its operations"
        );
        std::fs::write(
            &main,
            source.replace(declared, &format!("operations: {operations},")),
        )
        .expect("write the narrower plugin");
        self.bundled = Some(bundled);
        self
    }

    /// Bundle a copy of the repository's plugins whose GitHub provider
    /// declares only `verdicts`.
    fn with_github_verdicts(mut self, verdicts: &str) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        let main = bundled.join("github/main.js");
        let source = std::fs::read_to_string(&main).expect("the plugin source");
        let declared = "verdicts: [\"comment\", \"approve\", \"request-changes\"],";
        assert!(
            source.contains(declared),
            "the plugin declares its verdicts"
        );
        std::fs::write(
            &main,
            source.replace(declared, &format!("verdicts: {verdicts},")),
        )
        .expect("write the narrower plugin");
        self.bundled = Some(bundled);
        self
    }

    fn sources(&self) -> ExtensionSources {
        let root: &Path = self.directory.path();
        ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(self.bundled.clone().unwrap_or_else(bundled_plugins))
            .with_forge_api_base("github", self.api.clone())
    }
}

fn copy_directory(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create a fixture directory");
    for entry in std::fs::read_dir(from).expect("read the fixture directory") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture entry type").is_dir() {
            copy_directory(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy a fixture file");
        }
    }
}

fn bundled_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

/// Open the window with application state on disk, so a second window on the
/// same environment is a restart.
fn open(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    cx.update(proofread::init);
    let store =
        proofread::StateStore::at(environment.directory.path().join("state/workspace.json"));
    let (handle, view) = cx
        .update(|cx| proofread::open_with_state(environment.sources(), Some(store), cx))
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

/// Press `key`, let queued work run, and draw the window.
fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| window.press(key, cx))
        .expect("press");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.input(text, cx);
        window.render_frame(cx);
    })
    .expect("type");
    cx.run_until_parked();
}

/// Click the element `id` with the pointer.
fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id.to_owned(), cx);
        window.render_frame(cx);
    })
    .unwrap_or_else(|error| panic!("click {id}: {error}"));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn label_of(window: &gpui_kit::Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

/// What is typed in the summary field of the submission dialog.
fn summary_of(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Summary of the review"))
        .expect("the summary field")
        .value()
        .unwrap_or_default()
        .to_owned()
}

fn labels_of(window: &gpui_kit::Window, role: Role) -> Vec<String> {
    window
        .find_all_by_role(role)
        .into_iter()
        .filter(|element| element.visible())
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

/// Press Tab until the element `id` has the keyboard, as a reviewer reaches a
/// control with no pointer.
fn tab_to(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    for _ in 0..80 {
        window.render_frame(cx);
        if window.try_find(id.to_owned()).and_then(|e| e.focused()) == Some(true) {
            return;
        }
        window.press("tab", cx);
    }
    let focused: Vec<_> = window
        .elements()
        .into_iter()
        .filter(|e| e.focused() == Some(true))
        .map(|e| (e.label().map(str::to_owned), e.path().last().cloned()))
        .collect();
    panic!("{id} is not reachable with Tab; focused: {focused:?}");
}

/// The window of a reviewer, with what has to outlive it: the GitHub helper and
/// the directory of the account and drafts. Keep the whole `Reviewer` bound for
/// the test's duration (`let reviewer = reviewer(..)`, then `reviewer.handle()`);
/// destructuring it into `handle` and `..` drops the directory at once.
struct Reviewer {
    github: GitHub,
    environment: Environment,
    handle: AnyWindowHandle,
}

impl Reviewer {
    /// The window, while the reviewer stays bound.
    fn handle(&self) -> AnyWindowHandle {
        self.handle
    }
}

fn connect_account(cx: &mut TestAppContext, view: &Entity<proofread::Proofread>) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| host.connect_forge_account("github", TOKEN))
    })
    .expect("keep the account");
}

/// A reviewer with a connected account who has opened the pull request.
fn reviewer(cx: &mut TestAppContext, github: GitHub, environment: Option<Environment>) -> Reviewer {
    let environment = environment.unwrap_or_else(|| Environment::new(github.url()));
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view);
    open_pull_request(cx, handle);
    Reviewer {
        github,
        environment,
        handle,
    }
}

fn open_pull_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-p", cx);
        window.render_frame(cx);
        window.input(PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-draft-toggle").is_some()
    });
}

/// Write a private finding on the first changed line of the file on show.
fn write_line(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    press(cx, handle, "ctrl-alt-l");
    press(cx, handle, "ctrl-alt-l");
    type_text(cx, handle, words);
    press(cx, handle, "ctrl-enter");
}

/// Write a private finding with the command bound to `key`.
fn write_with(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
    press(cx, handle, key);
    type_text(cx, handle, words);
    press(cx, handle, "ctrl-enter");
}

/// Show the private draft.
fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let shown = cx
        .update_window(handle, |_, window, _| {
            window.try_find("proofread-draft-panel").is_some()
        })
        .unwrap();
    if !shown {
        press(cx, handle, "ctrl-alt-d");
    }
    settle_until(cx, handle, |window| {
        window.try_find("proofread-draft-panel").is_some()
    });
}

/// Press a finding's GitHub control with the pointer, from the shown draft:
/// it leaves a finding out of the review, or puts it back.
fn leave_out(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    click(cx, handle, &format!("proofread-draft-select/{id}"));
}

/// The same control, pressed to put a finding back (or in again).
fn put_back(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    leave_out(cx, handle, id);
}

/// Open the submission dialog from the keyboard.
fn begin_submission(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "ctrl-alt-s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission").is_some()
    });
}

fn choose(cx: &mut TestAppContext, handle: AnyWindowHandle, verdict: &str) {
    click(
        cx,
        handle,
        &format!("proofread-submission-verdict/{verdict}"),
    );
}

/// Ask for the preview and wait for it.
fn preview(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-submission-confirmation")
            .is_some()
            || window.try_find("proofread-submission-outcome").is_some()
            || window.try_find("proofread-submission-problem").is_some()
    });
}

/// Confirm the preview with the keyboard and wait for what came of it.
fn confirm(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-accepted").is_some()
            || window.try_find("proofread-submission-outcome").is_some()
    });
}

fn posted(github: &GitHub) -> Vec<serde_json::Value> {
    github
        .review_posts()
        .iter()
        .map(|request| serde_json::from_str(request.body.as_deref().unwrap()).unwrap())
        .collect()
}

/// Every byte of every request the endpoint received, as one text.
fn everything_received(github: &GitHub) -> String {
    github
        .received()
        .iter()
        .map(|request| {
            format!(
                "{} {} {}",
                request.method,
                request.target,
                request.body.clone().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[gpui_kit::test]
fn only_the_selection_is_submitted_at_the_pinned_head_with_its_verdict(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let coverage = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-coverage-total")
        })
        .unwrap();

    // Two distinguishable findings, on two files.
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        for words in [FIRST, SECOND] {
            let row = rows.iter().find(|row| row.contains(words)).expect("a row");
            assert!(
                row.contains("Selected for GitHub"),
                "a new finding is in the selection without any action, in words: {row}"
            );
        }
        assert!(
            label_of(window, "proofread-draft-heading")
                .unwrap()
                .contains("2 selected for GitHub")
        );
    })
    .unwrap();

    // Only the first goes to GitHub: the reviewer leaves the second out.
    leave_out(cx, handle, "finding-2");
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let first = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        let second = rows.iter().find(|row| row.contains(SECOND)).unwrap();
        assert!(first.contains("Selected for GitHub"), "{first}");
        assert!(second.contains("Left out of the GitHub review"), "{second}");
    })
    .unwrap();

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: none chosen yet"),
            "no verdict is preselected"
        );
        let blocked = label_of(window, "proofread-submission-blocked").unwrap();
        assert_eq!(
            blocked, "Choose a verdict first.",
            "the send control says why"
        );
        let selected = label_of(window, "proofread-submission-selected").unwrap();
        assert!(selected.starts_with("1 finding selected"), "{selected}");
    })
    .unwrap();
    // Nothing has been asked of GitHub's write endpoint, and asking for the
    // preview without a verdict does nothing either.
    press(cx, handle, "ctrl-enter");
    assert!(github.writes().is_empty());

    choose(cx, handle, "comment");
    type_text(cx, handle, "Two questions below.");
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-submission-confirmation")
                .is_some(),
            "the preview is offered: {:?}",
            [
                "proofread-submission",
                "proofread-submission-working",
                "proofread-submission-problem",
                "proofread-submission-outcome",
                "proofread-submission-blocked"
            ]
            .map(|id| (id, label_of(window, id)))
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "nothing is sent before the reviewer confirms: {:?}",
        github.writes()
    );

    // What the reviewer reads, from the prepared request itself.
    let (destination, account, revision, verdict, body, comment) = cx
        .update_window(handle, |_, window, _| {
            (
                label_of(window, "proofread-submission-confirm-destination").unwrap(),
                label_of(window, "proofread-submission-confirm-account").unwrap(),
                label_of(window, "proofread-submission-confirm-revision").unwrap(),
                label_of(window, "proofread-submission-confirm-verdict").unwrap(),
                label_of(window, "proofread-submission-confirm-body").unwrap(),
                label_of(window, "proofread-submission-confirm-comment/0").unwrap(),
            )
        })
        .unwrap();
    for part in ["octo/proofread#12", "Add the pull request reader"] {
        assert!(destination.contains(part), "{destination}");
    }
    assert!(account.contains("grace"), "{account}");
    assert!(
        revision.contains(HEAD_SHA) && revision.contains(BASE_SHA),
        "the full revisions are named: {revision}"
    );
    assert_eq!(verdict, "Verdict: Comment");
    assert_eq!(body, "Two questions below.");
    assert_eq!(
        comment,
        format!("src/lib.rs · line 2 · modified side: {FIRST}")
    );

    confirm(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let accepted = label_of(window, "proofread-submission-accepted").unwrap();
        assert!(
            accepted.starts_with("Review submitted to GitHub with the verdict Comment"),
            "{accepted}"
        );
        assert!(accepted.contains("pullrequestreview-7000"), "{accepted}");
    })
    .unwrap();

    // Exactly one request left the host, with exactly the first finding.
    let writes = github.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].method, "POST");
    assert_eq!(writes[0].target, REVIEWS_PATH);
    assert_eq!(
        writes[0].authorization.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    let sent = posted(&github).remove(0);
    assert_eq!(
        sent,
        serde_json::json!({
            "commit_id": HEAD_SHA,
            "event": "COMMENT",
            "body": "Two questions below.",
            "comments": [{"path": "src/lib.rs", "line": 2, "side": "RIGHT", "body": FIRST}],
        }),
        "the pinned head, the verdict, the summary and the first finding"
    );
    let all = everything_received(&github);
    assert!(
        !all.contains("SECOND") && !all.contains("needs an owner"),
        "the second finding is in no request at all: {all}"
    );

    // Both originals are still in the private draft: the first was sent, the
    // second was left out.
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let first = rows.iter().find(|row| row.contains(FIRST)).expect("kept");
        assert!(
            first.contains("Not selected: already sent to GitHub"),
            "{first}"
        );
        let second = rows.iter().find(|row| row.contains(SECOND)).expect("kept");
        assert!(second.contains("Left out of the GitHub review"), "{second}");
        assert_eq!(
            window.find("proofread-draft-toggle").label(),
            Some("Private draft, 2 private findings")
        );
        assert_eq!(
            label_of(window, "proofread-coverage-total"),
            coverage,
            "submitting changes no coverage mark"
        );
    })
    .unwrap();

    // A second submission does not send the first finding again by default.
    close_dialog(cx, handle);
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    confirm(cx, handle);
    let sent = posted(&github);
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1],
        serde_json::json!({"commit_id": HEAD_SHA, "event": "APPROVE"}),
        "nothing selected, nothing resent"
    );
}

#[gpui_kit::test]
fn a_finding_still_being_written_is_not_lost_by_asking_to_submit(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    press(cx, handle, "ctrl-alt-l");
    press(cx, handle, "ctrl-alt-l");
    type_text(cx, handle, "Half a thought");
    // The editor is a modal dialog: the submission cannot be opened beneath it.
    press(cx, handle, "ctrl-alt-s");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-submission").is_none());
        assert!(window.try_find("proofread-finding-editor").is_some());
    })
    .unwrap();
    // The words are still there to be saved.
    press(cx, handle, "ctrl-enter");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-draft-toggle").label(),
            Some("Private draft, 1 private finding")
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

// ---------------------------------------------------------------------------
// Verdicts
// ---------------------------------------------------------------------------

/// Open the dialog, choose `verdict` and (when given) type a summary.
fn prepare(cx: &mut TestAppContext, handle: AnyWindowHandle, verdict: &str, summary: Option<&str>) {
    begin_submission(cx, handle);
    choose(cx, handle, verdict);
    if let Some(summary) = summary {
        type_text(cx, handle, summary);
    }
}

fn close_dialog(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission").is_none()
    });
}

#[gpui_kit::test]
fn each_verdict_is_submitted_on_its_own_and_comment_and_request_changes_need_a_summary(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let coverage = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-coverage-total")
        })
        .unwrap();

    // Approve needs no words at all, and no finding.
    prepare(cx, handle, "approve", None);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-submission-blocked").is_none(),
            "nothing stops an approval"
        );
        assert_eq!(
            label_of(window, "proofread-submission-selected").as_deref(),
            Some("No findings selected. A verdict can be submitted on its own.")
        );
    })
    .unwrap();
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-confirm-verdict").as_deref(),
            Some("Verdict: Approve")
        );
        assert!(
            label_of(window, "proofread-submission-confirm-body")
                .unwrap()
                .starts_with("No summary")
        );
        assert_eq!(
            label_of(window, "proofread-submission-confirm-comments").as_deref(),
            Some("No comments on lines.")
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
    confirm(cx, handle);
    close_dialog(cx, handle);

    // Comment and Request changes with nothing to send need a summary, and say
    // so before anything is asked of GitHub.
    for (verdict, event, words, summary) in [
        ("comment", "COMMENT", "Comment", "Reads well to me."),
        (
            "request-changes",
            "REQUEST_CHANGES",
            "Request changes",
            "Please rework this.",
        ),
    ] {
        let asked = github.received().len();
        prepare(cx, handle, verdict, None);
        cx.update_window(handle, |_, window, _| {
            let blocked = label_of(window, "proofread-submission-blocked").unwrap();
            assert!(
                blocked.starts_with(&format!("{words} with no comment needs a summary")),
                "{blocked}"
            );
            assert_eq!(
                window.find("proofread-submission-review").disabled(),
                Some(true),
                "the control that continues is unavailable, and the reason is shown"
            );
        })
        .unwrap();
        press(cx, handle, "ctrl-enter");
        assert_eq!(
            github.received().len(),
            asked,
            "refused before GitHub is asked anything"
        );
        type_text(cx, handle, summary);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-submission-blocked").is_none());
        })
        .unwrap();
        preview(cx, handle);
        confirm(cx, handle);
        close_dialog(cx, handle);
        let sent = posted(&github).pop().unwrap();
        assert_eq!(
            sent,
            serde_json::json!({"commit_id": HEAD_SHA, "event": event, "body": summary}),
            "{words} with only a summary"
        );
    }

    let sent = posted(&github);
    assert_eq!(sent.len(), 3, "one request per submission: {sent:?}");
    assert_eq!(
        sent[0],
        serde_json::json!({"commit_id": HEAD_SHA, "event": "APPROVE"}),
        "an approval carries no body and no comments"
    );
    assert_eq!(github.writes().len(), 3);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-coverage-total"),
            coverage,
            "a verdict marks no file reviewed and unmarks none"
        );
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// General and file-level findings
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn findings_on_the_comparison_and_on_a_file_are_sent_in_the_summary_as_the_preview_says(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_with(cx, handle, "ctrl-alt-c", "GENERAL: split this up.");
    write_with(cx, handle, "ctrl-alt-f", "FILE: this file needs a header.");
    show_draft(cx, handle);

    prepare(cx, handle, "request-changes", Some("Some changes please."));
    preview(cx, handle);
    let (body, notes, comments) = cx
        .update_window(handle, |_, window, _| {
            (
                label_of(window, "proofread-submission-confirm-body").unwrap(),
                label_of(window, "proofread-submission-confirm-note/finding-2")
                    .into_iter()
                    .collect::<Vec<_>>(),
                label_of(window, "proofread-submission-confirm-comments").unwrap(),
            )
        })
        .unwrap();
    assert_eq!(
        body,
        "Some changes please.\n\nGENERAL: split this up.\n\nOn the file `src/lib.rs`:\nFILE: this file needs a header.",
        "the review's body, as it will be sent"
    );
    assert_eq!(
        notes,
        [
            "GitHub reviews have no file-level comments; this is sent in the summary, naming the file src/lib.rs."
        ],
        "the preview says where a finding on a file goes"
    );
    assert_eq!(comments, "No comments on lines.");
    assert!(github.writes().is_empty());
    confirm(cx, handle);

    let sent = posted(&github);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0],
        serde_json::json!({
            "commit_id": HEAD_SHA,
            "event": "REQUEST_CHANGES",
            "body": body,
        }),
        "the body the preview showed, with no comment on any line"
    );
}

// ---------------------------------------------------------------------------
// Confirmation
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn nothing_is_sent_without_confirmation_and_one_confirmation_sends_once(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);

    prepare(cx, handle, "comment", Some("Kept for later."));
    preview(cx, handle);
    // Escape closes the preview and sends nothing.
    close_dialog(cx, handle);
    assert!(github.writes().is_empty(), "cancelling sends nothing");

    // Everything is where it was left: the verdict, the summary, the selection.
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: Comment")
        );
        assert_eq!(summary_of(window), "Kept for later.");
        assert!(
            label_of(window, "proofread-submission-selected")
                .unwrap()
                .starts_with("1 finding selected")
        );
    })
    .unwrap();
    // Going back from the preview sends nothing either.
    preview(cx, handle);
    click(cx, handle, "proofread-submission-back");
    assert!(github.writes().is_empty());
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-submission-confirmation")
                .is_none()
        );
        assert!(window.try_find("proofread-submission-review").is_some());
    })
    .unwrap();

    // Asking again and confirming twice in a row posts once.
    preview(cx, handle);
    press(cx, handle, "ctrl-shift-enter");
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-accepted").is_some()
    });
    assert_eq!(github.writes().len(), 1, "{:?}", github.writes());
    assert_eq!(github.review_posts().len(), 1);
}

// ---------------------------------------------------------------------------
// The pull request moves
// ---------------------------------------------------------------------------

/// The window's slow clock, run long enough that a pull request is looked at.
fn look_again(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..12 {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn update_review(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    look_again(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-revision-notice").is_some()
    });
    press(cx, handle, "ctrl-shift-u");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
            && window.try_find("proofread-revision-notice").is_none()
    });
}

#[gpui_kit::test]
fn a_pull_request_that_moved_pauses_the_submission_and_an_update_resumes_it_at_the_moved_line(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);

    // Someone pushes before the reviewer submits.
    github.advance(pushed_pull_request());
    prepare(cx, handle, "comment", Some("About the reader."));
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-outcome").is_some()
    });
    let outcome = cx
        .update_window(handle, |_, window, _| {
            assert!(
                window
                    .try_find("proofread-submission-confirmation")
                    .is_none()
            );
            label_of(window, "proofread-submission-outcome").unwrap()
        })
        .unwrap();
    assert!(
        outcome.contains(HEAD_SHA) && outcome.contains(NEWER_HEAD_SHA),
        "the old and the new head are named: {outcome}"
    );
    assert!(
        outcome.contains("Nothing was sent")
            && outcome.contains("Update the review (Ctrl+Shift+U)"),
        "{outcome}"
    );
    assert!(github.writes().is_empty(), "nothing is posted");

    // Everything the reviewer decided is kept.
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: Comment")
        );
        assert_eq!(summary_of(window), "About the reader.");
    })
    .unwrap();
    close_dialog(cx, handle);

    // The reviewer updates; the finding moved with its line.
    update_review(cx, handle);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let row = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        assert!(
            row.contains("Selected for GitHub") && row.contains("moved from line 2"),
            "still selected, now at line 3: {row}"
        );
    })
    .unwrap();
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            summary_of(window),
            "About the reader.",
            "the summary survived the pause and the update"
        );
    })
    .unwrap();
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-confirm-comment/0").unwrap(),
            format!("src/lib.rs · line 3 · modified side · moved from line 2: {FIRST}")
        );
        assert!(
            label_of(window, "proofread-submission-confirm-revision")
                .unwrap()
                .contains(NEWER_HEAD_SHA),
            "the updated head"
        );
    })
    .unwrap();
    confirm(cx, handle);
    let sent = posted(&github);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["comments"],
        serde_json::json!([{"path": "src/lib.rs", "line": 3, "side": "RIGHT", "body": FIRST}]),
        "sent at the line it moved to, never somewhere else"
    );
    assert_eq!(sent[0]["commit_id"], NEWER_HEAD_SHA);
}

#[gpui_kit::test]
fn a_pull_request_that_moves_while_the_preview_is_open_pauses_at_the_confirmation(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-submission-confirmation")
                .is_some()
        );
    })
    .unwrap();

    github.advance(pushed_pull_request());
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-outcome").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        assert!(
            outcome.contains(HEAD_SHA) && outcome.contains(NEWER_HEAD_SHA),
            "{outcome}"
        );
        assert!(window.try_find("proofread-submission-accepted").is_none());
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: Approve"),
            "the verdict is kept"
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "the confirmed review was not sent"
    );
}

#[gpui_kit::test]
fn a_finding_whose_line_was_not_found_after_an_update_cannot_be_submitted(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    github.advance(rewritten_pull_request());
    update_review(cx, handle);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let row = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        assert!(
            row.contains("Not selected: it cannot be sent")
                && row.contains("Place it on a line, keep it as it is, or remove it"),
            "the update released it, and the draft says why: {row}"
        );
        assert_eq!(
            window.find("proofread-draft-select/finding-1").disabled(),
            Some(true)
        );
    })
    .unwrap();
    // Choosing it anyway does nothing.
    click(cx, handle, "proofread-draft-select/finding-1");
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-selected").as_deref(),
            Some("No findings selected. A verdict can be submitted on its own.")
        );
    })
    .unwrap();
    choose(cx, handle, "approve");
    preview(cx, handle);
    confirm(cx, handle);
    let sent = posted(&github);
    assert_eq!(
        sent[0],
        serde_json::json!({"commit_id": NEWER_HEAD_SHA, "event": "APPROVE"}),
        "the unplaced finding went nowhere, not even into the body"
    );
    assert!(!everything_received(&github).contains(FIRST));
}

// ---------------------------------------------------------------------------
// Lines GitHub's diff does not contain
// ---------------------------------------------------------------------------

/// The diff GitHub shows for the library when only its first line changed: the
/// second line, where the reviewer wrote, is not in it.
const NARROW_PATCH: &str = "@@ -1 +1 @@\n-fn one() {}\n+fn changed() {}";
/// The diff GitHub shows when the second line is part of it.
const WIDE_PATCH: &str = "@@ -1 +1,2 @@\n fn one() {}\n+fn two_reader() {}";

#[gpui_kit::test]
fn a_line_outside_githubs_diff_is_named_and_blocked_never_moved_elsewhere(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).with_patch("src/lib.rs", NARROW_PATCH);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some("Have a look."));
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-outcome").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        for part in [
            "src/lib.rs line 2 (modified side, “FIRST: why are there two readers",
            "not in GitHub's diff of this pull request",
            "Nothing was sent",
            "it was not moved anywhere else",
        ] {
            assert!(outcome.contains(part), "{part}: {outcome}");
        }
        assert!(
            window
                .try_find("proofread-submission-confirmation")
                .is_none()
        );
    })
    .unwrap();
    assert!(github.writes().is_empty(), "nothing is sent");
    close_dialog(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let row = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        assert!(
            row.contains("Selected for GitHub") && row.contains("line 2 of src/lib.rs"),
            "the finding is where it was and still selected: {row}"
        );
    })
    .unwrap();

    // Once GitHub's diff contains the line, the same finding goes out at it.
    github.set_patch("src/lib.rs", Some(WIDE_PATCH));
    prepare_again(cx, handle);
    preview(cx, handle);
    confirm(cx, handle);
    assert_eq!(
        posted(&github)[0]["comments"],
        serde_json::json!([{"path": "src/lib.rs", "line": 2, "side": "RIGHT", "body": FIRST}])
    );
}

/// Open the dialog again on a review whose verdict and summary were kept.
fn prepare_again(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_ne!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: none chosen yet"),
            "the verdict was kept"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_line_githubs_own_answer_refuses_is_shown_and_the_draft_is_kept(cx: &mut TestAppContext) {
    // No diff to check against (as for a large file): GitHub decides.
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    github.reject_reviews_with(422, "Line could not be resolved");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "request-changes", Some("Please look."));
    preview(cx, handle);
    confirm(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        for part in [
            "was not submitted and nothing was published",
            "HTTP 422",
            "Line could not be resolved",
            "summary, verdict and selection are kept",
        ] {
            assert!(outcome.contains(part), "{part}: {outcome}");
        }
        assert!(window.try_find("proofread-submission-accepted").is_none());
        assert_eq!(summary_of(window), "Please look.");
    })
    .unwrap();
    assert_eq!(github.writes().len(), 1, "one attempt, no automatic retry");
    close_dialog(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let row = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        assert!(row.contains("Selected for GitHub"), "{row}");
    })
    .unwrap();
}

// ---------------------------------------------------------------------------
// Refusals and silence
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn a_review_github_refuses_is_never_shown_as_submitted_and_a_retry_sends_once(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    github.reject_reviews_with(422, "Can not approve your own pull request");
    prepare(cx, handle, "approve", Some("Looks good."));
    preview(cx, handle);
    confirm(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        assert!(
            outcome.contains("Can not approve your own pull request"),
            "{outcome}"
        );
        assert!(outcome.contains("HTTP 422"), "{outcome}");
        assert!(window.try_find("proofread-submission-accepted").is_none());
        assert_eq!(summary_of(window), "Looks good.", "the summary is kept");
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: Approve")
        );
        assert!(
            label_of(window, "proofread-submission-finding/finding-1").is_some(),
            "the selection is kept"
        );
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1);

    // The reviewer chooses another verdict and tries again: it is sent once.
    github.on_review(ReplyBehavior::Accept);
    choose(cx, handle, "comment");
    preview(cx, handle);
    confirm(cx, handle);
    assert_eq!(
        github.review_posts().len(),
        2,
        "the refusal, then the retry"
    );
    let sent = posted(&github);
    assert_eq!(sent[0]["event"], "APPROVE");
    assert_eq!(sent[1]["event"], "COMMENT");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-submission-accepted").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_dropped_connection_is_not_known_to_have_been_received_and_nothing_is_resent(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    github.on_review(ReplyBehavior::Drop);
    prepare(cx, handle, "comment", Some("Hello."));
    preview(cx, handle);
    confirm(cx, handle);
    // Give any automatic retry every chance to show itself.
    for _ in 0..20 {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        assert!(outcome.contains("not known whether"), "{outcome}");
        assert!(
            outcome.contains(PR_URL),
            "it points at the pull request: {outcome}"
        );
        assert!(
            outcome.contains("does not send it again by itself"),
            "{outcome}"
        );
        assert!(window.try_find("proofread-submission-accepted").is_none());
        assert_eq!(summary_of(window), "Hello.");
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1, "never resent by itself");
    close_dialog(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let row = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        assert!(
            row.contains("Not selected: an earlier attempt may have reached GitHub"),
            "out of the selection until the attempt is settled: {row}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_unreachable_service_stops_a_submission_before_anything_is_sent(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    github.stop();
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-outcome").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        assert!(
            outcome.contains("Couldn't reach GitHub") && outcome.contains("nothing was sent"),
            "{outcome}"
        );
        assert!(window.try_find("proofread-submission-accepted").is_none());
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

// ---------------------------------------------------------------------------
// Account and provider
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn without_an_account_the_submission_says_so_and_keeps_everything(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    open_pull_request(cx, handle);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some("Anonymous so far."));
    press(cx, handle, "ctrl-enter");
    cx.update_window(handle, |_, window, _| {
        let problem = label_of(window, "proofread-submission-problem").unwrap();
        assert!(
            problem.contains("none is connected") && problem.contains("selection are kept"),
            "{problem}"
        );
        assert!(window.try_find("proofread-submission-connect").is_some());
        assert_eq!(summary_of(window), "Anonymous so far.");
    })
    .unwrap();
    click(cx, handle, "proofread-submission-connect");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-account-token").is_some()
                || window.try_find("proofread-account-connect").is_some(),
            "the account dialog is open"
        );
        assert!(window.try_find("proofread-submission").is_none());
    })
    .unwrap();

    // Connecting the account leads back to the submission, with the verdict and
    // the summary the reviewer had, not to the review.
    type_text(cx, handle, TOKEN);
    click(cx, handle, "proofread-account-connect");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: Comment")
        );
        assert_eq!(summary_of(window), "Anonymous so far.");
        assert!(window.try_find("proofread-account-connect").is_none());
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_provider_that_does_not_submit_reviews_says_so_instead_of_offering_to(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url())
        .with_github_operations("[\"open\", \"threads\", \"reply\", \"revisions\"]");
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, Some(environment));
    write_line(cx, handle, FIRST);
    press(cx, handle, "ctrl-alt-s");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-submission").is_none());
        let notice = label_of(window, "proofread-finding-notice").unwrap();
        assert!(
            notice.contains("GitHub does not take reviews from Proofread"),
            "{notice}"
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

// ---------------------------------------------------------------------------
// Restart, keyboard and layout
// ---------------------------------------------------------------------------

#[gpui_kit::test]
fn the_selection_and_the_summary_survive_a_restart_and_the_verdict_is_chosen_again(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    show_draft(cx, handle);
    leave_out(cx, handle, "finding-1");
    prepare(
        cx,
        handle,
        "request-changes",
        Some("A summary to keep\nacross a restart."),
    );
    close_dialog(cx, handle);

    // A second application context on the same data directory is a restart.
    let mut restarted = cx.new_app();
    let (handle, _view) = open(&mut restarted, &environment);
    open_pull_request(&mut restarted, handle);
    show_draft(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            let rows = labels_of(window, Role::ListItem);
            let first = rows.iter().find(|row| row.contains(FIRST)).unwrap();
            let second = rows.iter().find(|row| row.contains(SECOND)).unwrap();
            assert!(first.contains("Left out of the GitHub review"), "{first}");
            assert!(second.contains("Selected for GitHub"), "{second}");
            assert!(
                label_of(window, "proofread-draft-heading")
                    .unwrap()
                    .contains("1 selected for GitHub")
            );
        })
        .unwrap();
    begin_submission(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "A summary to keep\nacross a restart.");
            assert_eq!(
                label_of(window, "proofread-submission-verdict-label").as_deref(),
                Some("Verdict: none chosen yet"),
                "a verdict is chosen each time, never carried over"
            );
            assert!(
                label_of(window, "proofread-submission-selected")
                    .unwrap()
                    .starts_with("1 finding selected")
            );
        })
        .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_review_is_selected_chosen_and_confirmed_from_the_keyboard_alone(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    press(cx, handle, "ctrl-alt-d");
    // Leave it out with Tab and Enter, and put it back with Enter again.
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-draft-select/finding-1");
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let rows = labels_of(window, Role::ListItem);
        assert!(
            rows.iter()
                .any(|row| row.contains(FIRST) && row.contains("Left out of the GitHub review")),
            "{rows:?}"
        );
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let rows = labels_of(window, Role::ListItem);
        assert!(
            rows.iter()
                .any(|row| row.contains(FIRST) && row.contains("Selected for GitHub")),
            "{rows:?}"
        );
        // The focus is visible: the control that has it says so.
        assert_eq!(
            window.find("proofread-draft-select/finding-1").focused(),
            Some(true)
        );
    })
    .unwrap();

    // Open the submission with its key, choose the verdict with its chord (the
    // summary keeps Tab for itself) and review it.
    press(cx, handle, "ctrl-alt-s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission").is_some()
    });
    press(cx, handle, "ctrl-alt-2");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: Approve")
        );
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-submission-confirmation")
            .is_some()
    });
    assert!(github.writes().is_empty());
    confirm(cx, handle);
    assert_eq!(
        posted(&github)[0],
        serde_json::json!({
            "commit_id": HEAD_SHA,
            "event": "APPROVE",
            "comments": [{"path": "src/lib.rs", "line": 2, "side": "RIGHT", "body": FIRST}],
        })
    );
}

#[gpui_kit::test]
fn a_long_preview_scrolls_inside_the_dialog_at_the_smallest_window(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let long = "a long line of review words, ".repeat(16);
    write_line(cx, handle, &long);
    show_draft(cx, handle);
    press(cx, handle, "escape");
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
    );
    prepare(cx, handle, "comment", Some("Long."));
    preview(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // The dialog is over the window, so it costs the diff nothing.
        let half = window.viewport_size().height / 2.;
        assert!(
            window.find("diff-body").bounds().size.height >= half,
            "the diff keeps half the window with the submission open"
        );
        assert!(window.find("proofread-submission-send").visible());
    })
    .unwrap();
    press(cx, handle, "escape");
    // The smallest window the workspace is designed for.
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(640.), gpui_kit::px(480.)),
    );
    begin_submission(cx, handle);
    choose(cx, handle, "comment");
    preview(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let viewport = window.viewport_size();
        let dialog = window.find("dialog").bounds();
        assert!(
            dialog.right() <= viewport.width && dialog.bottom() <= viewport.height,
            "the dialog fits the window: {dialog:?} in {viewport:?}"
        );
        assert!(
            window.find("proofread-submission-send").visible(),
            "the control that submits stays on screen"
        );
        assert!(window.find("proofread-submission-back").visible());
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_verdict_the_provider_does_not_declare_is_shown_as_unavailable(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url()).with_github_verdicts("[\"comment\"]");
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, Some(environment));
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_ne!(
            window
                .find("proofread-submission-verdict/comment")
                .disabled(),
            Some(true)
        );
        for verdict in ["approve", "request-changes"] {
            let button = window.find(format!("proofread-submission-verdict/{verdict}"));
            assert_eq!(button.disabled(), Some(true), "{verdict}");
            assert!(
                button
                    .label()
                    .unwrap()
                    .ends_with("not offered by this provider"),
                "said in words: {:?}",
                button.label()
            );
        }
    })
    .unwrap();
    // Not even its chord chooses one.
    press(cx, handle, "ctrl-alt-2");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-submission-verdict-label").as_deref(),
            Some("Verdict: none chosen yet")
        );
        assert!(
            label_of(window, "proofread-submission-problem")
                .unwrap()
                .contains("does not take the verdict Approve")
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

// ---------------------------------------------------------------------------
// What was actually published
// ---------------------------------------------------------------------------

/// Another run of the application on the same data directory, with the account
/// connected and the pull request open again.
fn restart(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (TestAppContext, AnyWindowHandle) {
    let mut app = cx.new_app();
    let (handle, view) = open(&mut app, environment);
    connect_account(&mut app, &view);
    open_pull_request(&mut app, handle);
    (app, handle)
}

/// The publication files of the review, as the application keeps them.
fn publication_files(environment: &Environment) -> Vec<PathBuf> {
    let directory = environment.directory.path().join("state/publications");
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect()
}

fn publication_text(environment: &Environment) -> String {
    let files = publication_files(environment);
    assert_eq!(
        files.len(),
        1,
        "one review, one publication file: {files:?}"
    );
    std::fs::read_to_string(&files[0]).expect("read the publication file")
}

/// The records of the review's publication file.
fn records(environment: &Environment) -> Vec<serde_json::Value> {
    let document: serde_json::Value =
        serde_json::from_str(&publication_text(environment)).expect("a readable document");
    document["publications"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn draft_text(environment: &Environment) -> String {
    std::fs::read_dir(environment.directory.path().join("state/drafts"))
        .expect("the drafts directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().ends_with(".json"))
        .filter(|path| !path.to_string_lossy().ends_with(".replies.json"))
        .map(|path| std::fs::read_to_string(path).expect("a draft"))
        .collect()
}

/// Every label in the window, visible or not.
fn all_labels(window: &gpui_kit::Window) -> Vec<String> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

fn says(window: &gpui_kit::Window, part: &str) -> bool {
    all_labels(window).iter().any(|label| label.contains(part))
}

fn draft_row(window: &gpui_kit::Window, words: &str) -> String {
    labels_of(window, Role::ListItem)
        .into_iter()
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("a draft row about {words}"))
}

fn open_history(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "ctrl-alt-h");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-history").is_some()
    });
}

fn close_history(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-history").is_none()
    });
}

/// Two findings; the first goes to GitHub with the verdict Approve.
fn first_of_two_sent(cx: &mut TestAppContext, github: GitHub) -> Reviewer {
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    show_draft(cx, handle);
    leave_out(cx, handle, "finding-2");
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    confirm(cx, handle);
    close_dialog(cx, handle);
    reviewer
}

/// Submit the selection with the verdict Comment and a summary, from the draft.
fn submit_comment(cx: &mut TestAppContext, handle: AnyWindowHandle, summary: &str) {
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some(summary));
    preview(cx, handle);
    confirm(cx, handle);
}

#[gpui_kit::test]
fn what_was_sent_is_remembered_after_a_restart_and_is_not_sent_again(cx: &mut TestAppContext) {
    let Reviewer {
        github,
        environment,
        handle,
    } = first_of_two_sent(cx, GitHub::serving([pull_request()]));

    // At once: the finding says where it went, and the draft counts it.
    cx.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Sent to GitHub"), "{row}");
        assert!(
            row.contains("Not selected: already sent to GitHub"),
            "a sent finding is not selected again: {row}"
        );
        assert!(
            label_of(window, "proofread-draft-heading")
                .unwrap()
                .contains("1 sent to GitHub")
        );
        assert!(
            window
                .find_all_by_label("1 sent")
                .iter()
                .any(|note| note.visible()),
            "the file's row says `1 sent` in words"
        );
    })
    .unwrap();
    // The record is on disk before anyone is told it was sent.
    let on_disk = records(&environment);
    assert_eq!(on_disk.len(), 1);
    assert_eq!(on_disk[0]["state"], "confirmed");
    assert_eq!(on_disk[0]["head"], HEAD_SHA);
    assert_eq!(on_disk[0]["verdict"], "approve");
    assert_eq!(on_disk[0]["findings"][0]["text"], FIRST);
    assert_eq!(on_disk[0]["findings"][0]["place"]["line"], 2);

    // Close and reopen.
    let (mut app, handle) = restart(cx, &environment);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let first = draft_row(window, FIRST);
        let second = draft_row(window, SECOND);
        assert!(first.contains("Sent to GitHub on 20"), "{first}");
        assert!(
            first.contains(
                "in a review with the verdict Approve, at head 9f8e7d6 (src/lib.rs, line 2)"
            ),
            "{first}"
        );
        assert!(
            first.contains("#pullrequestreview-7000"),
            "the link: {first}"
        );
        assert!(
            first.contains("Not selected: already sent to GitHub"),
            "{first}"
        );
        assert!(second.contains("Private: never sent"), "{second}");
    })
    .unwrap();

    // The history lists the submission exactly as sent.
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(window, "✓ Sent to GitHub · confirmed by GitHub · 20"));
        assert!(says(window, "octo/proofread#12") || says(window, "octo/proofread"));
        assert!(says(
            window,
            &format!("Verdict: Approve · head {HEAD_SHA} · base {BASE_SHA}")
        ));
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
        assert!(says(window, "#pullrequestreview-7000"));
        assert!(says(window, " · as "), "the account");
    })
    .unwrap();
    close_history(&mut app, handle);

    // The dialog does not carry the first finding again.
    begin_submission(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-submission-selected")
                .unwrap()
                .starts_with("No findings selected")
        );
    })
    .unwrap();
    close_dialog(&mut app, handle);

    // A second submission of only the second finding sends only the second.
    show_draft(&mut app, handle);
    put_back(&mut app, handle, "finding-2");
    submit_comment(&mut app, handle, "The second one.");
    let bodies = posted(&github);
    assert_eq!(bodies.len(), 2, "one review each, nothing resent");
    let second = bodies[1].to_string();
    assert!(
        second.contains(SECOND) && !second.contains(FIRST),
        "{second}"
    );
    assert_eq!(bodies[0]["comments"][0]["body"], FIRST);
}

#[gpui_kit::test]
fn editing_or_removing_a_sent_original_leaves_the_published_copy_as_sent(cx: &mut TestAppContext) {
    let Reviewer {
        github: _github,
        environment,
        ..
    } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    let (mut app, handle) = restart(cx, &environment);
    show_draft(&mut app, handle);
    click(&mut app, handle, "proofread-draft-edit/finding-1");
    app.update_window(handle, |_, window, cx| window.press("ctrl-a", cx))
        .unwrap();
    type_text(&mut app, handle, "FIRST, reworded after sending.");
    press(&mut app, handle, "ctrl-enter");
    settle_until(&mut app, handle, |window| {
        window.try_find("proofread-finding-editor").is_none()
    });
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, "reworded after sending");
        assert!(row.contains("Edited since it was sent"), "{row}");
        assert!(
            row.contains("Not selected: already sent to GitHub"),
            "editing does not select it: {row}"
        );
    })
    .unwrap();
    // On the finding itself, the published copy is read beside the new words.
    press(&mut app, handle, "escape");
    press(&mut app, handle, "[");
    settle_until(&mut app, handle, |window| {
        window.try_find("proofread-finding/finding-1").is_some()
    });
    app.update_window(handle, |_, window, _| {
        let card = label_of(window, "proofread-finding/finding-1").unwrap();
        assert!(card.contains("reworded after sending"), "{card}");
        assert!(card.contains("Edited since it was sent"), "{card}");
        assert!(
            card.contains(&format!("says: {FIRST}")),
            "the copy as sent: {card}"
        );
    })
    .unwrap();
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
        assert!(!says(
            window,
            "Comment as sent on src/lib.rs, line 2: FIRST, reworded"
        ));
    })
    .unwrap();
    close_history(&mut app, handle);
    let drafts = draft_text(&environment);
    let published = publication_text(&environment);
    assert!(drafts.contains("reworded after sending") && !drafts.contains(FIRST));
    assert!(published.contains(FIRST) && !published.contains("reworded"));

    // Removing the original leaves the record.
    show_draft(&mut app, handle);
    click(&mut app, handle, "proofread-draft-remove/finding-1");
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
        assert!(says(window, "✓ Sent to GitHub"));
    })
    .unwrap();
    assert!(publication_text(&environment).contains(FIRST));
}

#[gpui_kit::test]
fn selecting_a_sent_finding_again_on_purpose_warns_in_the_row_and_the_preview(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        github,
        environment,
        ..
    } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    let (mut app, handle) = restart(cx, &environment);
    show_draft(&mut app, handle);
    put_back(&mut app, handle, "finding-1");
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Selected for GitHub"), "{row}");
        assert!(row.contains("Already sent to GitHub on"), "{row}");
        assert!(row.contains("posts a second copy"), "{row}");
    })
    .unwrap();
    prepare(&mut app, handle, "comment", Some("Again, on purpose."));
    app.update_window(handle, |_, window, _| {
        let listed = label_of(window, "proofread-submission-finding/finding-1").unwrap();
        assert!(listed.contains("second copy"), "{listed}");
    })
    .unwrap();
    preview(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let warning = label_of(window, "proofread-submission-confirm-again/finding-1").unwrap();
        assert!(
            warning.contains("Already sent to GitHub on") && warning.contains("second copy"),
            "{warning}"
        );
    })
    .unwrap();
    assert_eq!(
        github.review_posts().len(),
        1,
        "nothing before the confirmation"
    );
    confirm(&mut app, handle);
    assert_eq!(github.review_posts().len(), 2);
    assert_eq!(records(&environment).len(), 2);
    close_dialog(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(
            row.contains("Sent to GitHub 2 times"),
            "listed each time: {row}"
        );
        assert!(
            row.contains("Not selected: already sent to GitHub"),
            "putting it in was for that submission only: {row}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_verdict_on_its_own_is_a_publication_too(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github: _github,
        environment,
        handle,
        ..
    } = reviewer(cx, github, None);
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    confirm(cx, handle);
    close_dialog(cx, handle);
    let (mut app, handle) = restart(cx, &environment);
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(window, "✓ Sent to GitHub"));
        assert!(says(window, &format!("Verdict: Approve · head {HEAD_SHA}")));
        assert!(says(
            window,
            "No summary: the review carried only its verdict and comments."
        ));
    })
    .unwrap();
    assert!(
        records(&environment)[0]["findings"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[gpui_kit::test]
fn a_review_github_refused_is_remembered_as_not_submitted_and_never_as_sent(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    github.reject_reviews_with(422, "Can not approve your own pull request");
    let Reviewer {
        github: _github,
        environment,
        handle,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    submit_comment(cx, handle, "Please look.");
    assert_eq!(records(&environment)[0]["state"], "not-submitted");
    let (mut app, handle) = restart(cx, &environment);
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            "✗ Not submitted · GitHub did not accept it, nothing was published"
        ));
        assert!(
            says(window, "GitHub said:") && says(window, "Can not approve your own pull request")
        );
        assert!(!says(window, "✓ Sent to GitHub"));
    })
    .unwrap();
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Private: never sent"), "{row}");
        assert!(
            row.contains("Selected for GitHub"),
            "the selection is kept: {row}"
        );
    })
    .unwrap();
}

/// A review whose answer never came: the finding was selected, the connection
/// dropped, and the application was restarted.
fn dropped_and_restarted(
    cx: &mut TestAppContext,
) -> (GitHub, Environment, TestAppContext, AnyWindowHandle) {
    let github = GitHub::serving([pull_request()]);
    github.on_review(ReplyBehavior::Drop);
    let Reviewer {
        github,
        environment,
        handle,
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    submit_comment(cx, handle, "Please look.");
    assert_eq!(records(&environment)[0]["state"], "not-confirmed");
    let (app, handle) = restart(cx, &environment);
    (github, environment, app, handle)
}

#[gpui_kit::test]
fn a_review_with_no_answer_is_remembered_as_not_confirmed_and_resubmitting_warns(
    cx: &mut TestAppContext,
) {
    let (github, environment, mut app, handle) = dropped_and_restarted(cx);
    github.on_review(ReplyBehavior::Accept);
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            "? Not confirmed · it is not known whether GitHub received it"
        ));
        assert!(!says(window, "✓ Sent to GitHub"));
        assert!(says(
            window,
            "Check the pull request at https://github.com/octo/proofread/pull/12"
        ));
        assert!(says(window, "It is on GitHub") && says(window, "It is not on GitHub"));
    })
    .unwrap();
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Not confirmed:"), "{row}");
        assert!(
            row.contains("Not selected: an earlier attempt may have reached GitHub"),
            "{row}"
        );
        assert!(!row.contains("Sent to GitHub on"), "{row}");
        assert!(
            label_of(window, "proofread-draft-heading")
                .unwrap()
                .contains("0 sent to GitHub")
        );
    })
    .unwrap();
    // Submitting again is the reviewer's choice, and says so in the dialog and
    // in the preview.
    put_back(&mut app, handle, "finding-1");
    prepare(&mut app, handle, "comment", Some("Trying again."));
    app.update_window(handle, |_, window, _| {
        let uncertain = label_of(window, "proofread-submission-uncertain").unwrap();
        assert!(uncertain.contains("may have reached GitHub"), "{uncertain}");
        assert!(uncertain.contains("Check the pull request"), "{uncertain}");
    })
    .unwrap();
    preview(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let warning = label_of(window, "proofread-submission-confirm-again/finding-1").unwrap();
        assert!(warning.contains("may have reached GitHub"), "{warning}");
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1, "never resent by itself");
    press(&mut app, handle, "escape");

    // The reviewer checked: it is on GitHub. Worded as the reviewer's own word.
    open_history(&mut app, handle);
    let id = records(&environment)[0]["id"].as_str().unwrap().to_owned();
    click(
        &mut app,
        handle,
        &format!("proofread-history-on-github/{id}"),
    );
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            "✓ Sent to GitHub · recorded by you, not confirmed by GitHub"
        ));
        assert!(!says(window, "· confirmed by GitHub"));
    })
    .unwrap();
    let record = &records(&environment)[0];
    assert_eq!(record["state"], "confirmed");
    assert_eq!(record["settled_by"], "reviewer");
    assert!(record.get("review_id").is_none(), "no review id is known");
    close_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Sent to GitHub"), "{row}");
        assert!(
            row.contains("Not selected: already sent to GitHub"),
            "out of the selection: {row}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_not_confirmed_review_is_read_and_settled_as_not_on_github_from_the_keyboard_alone(
    cx: &mut TestAppContext,
) {
    let (_github, environment, mut app, handle) = dropped_and_restarted(cx);
    let id = records(&environment)[0]["id"].as_str().unwrap().to_owned();
    press(&mut app, handle, "ctrl-alt-h");
    settle_until(&mut app, handle, |window| {
        window.try_find("proofread-history").is_some()
    });
    app.update_window(handle, |_, window, cx| {
        // Read it: the record names itself, where it went and what it carried.
        assert!(says(window, "? Not confirmed"));
        assert!(says(window, "Verdict: Comment"));
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
        tab_to(window, cx, &format!("proofread-history-not-on-github/{id}"));
        window.press("space", cx);
        window.render_frame(cx);
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(says(
            window,
            "✗ Not submitted · you checked: it is not on GitHub"
        ));
        assert!(!says(window, "? Not confirmed ·"));
    })
    .unwrap();
    assert_eq!(records(&environment)[0]["state"], "not-submitted");
    assert_eq!(records(&environment)[0]["settled_by"], "reviewer");
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Private: never sent"), "{row}");
        assert!(row.contains("Selected for GitHub"), "{row}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_application_that_ended_while_github_held_the_answer_reopens_with_it_not_confirmed(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    github.on_review(ReplyBehavior::Hold);
    let Reviewer {
        github,
        environment,
        handle,
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some("Please look."));
    preview(cx, handle);

    // The application is "ended" the moment the endpoint holds the request: what
    // is on disk then is all a later run has. A watcher takes that picture while
    // this thread waits out the held answer.
    let state = environment.directory.path().join("state");
    let at_that_moment = tempfile::tempdir().expect("a place for the picture");
    let (seen, pending) = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while github.review_posts().is_empty() {
                assert!(std::time::Instant::now() < deadline, "the request was made");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            copy_directory(&state, &at_that_moment.path().join("state"));
            github.review_posts().len()
        });
        press(cx, handle, "ctrl-shift-enter");
        let seen = watcher.join().expect("the watcher");
        (seen, ())
    });
    let () = pending;
    assert_eq!(seen, 1);

    // A later run on what the dead one left behind.
    let after = Environment::new(github.url());
    copy_directory(
        &at_that_moment.path().join("state"),
        &after.directory.path().join("state"),
    );
    let written: serde_json::Value =
        serde_json::from_str(&publication_text(&after)).expect("the history");
    assert_eq!(
        written["publications"][0]["state"], "pending",
        "the attempt was written down before the request left"
    );
    let (mut app, handle) = restart(cx, &after);
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            "? Not confirmed · it is not known whether GitHub received it"
        ));
        assert!(says(window, "closed before the answer arrived"));
        assert!(!says(window, "✓ Sent to GitHub"));
    })
    .unwrap();
    assert_eq!(records(&after)[0]["state"], "not-confirmed");
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(
            row.contains("Not confirmed:") && !row.contains("Sent to GitHub on"),
            "{row}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn after_a_review_update_the_record_keeps_the_old_head_and_the_finding_still_says_it_was_sent(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        github,
        environment,
        handle,
    } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    github.advance(pushed_pull_request());
    update_review(cx, handle);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(
            row.contains("moved from line 2"),
            "carried to the new comparison: {row}"
        );
        assert!(row.contains("Sent to GitHub"), "{row}");
        assert!(
            row.contains("at head 9f8e7d6 (src/lib.rs, line 2)"),
            "as sent: {row}"
        );
    })
    .unwrap();
    open_history(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(says(window, &format!("head {HEAD_SHA} ")));
        assert!(!says(window, &format!("head {NEWER_HEAD_SHA}")));
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
    })
    .unwrap();
    assert_eq!(records(&environment)[0]["head"], HEAD_SHA);
}

#[gpui_kit::test]
fn an_unreadable_publication_file_is_kept_reported_and_nothing_is_submitted_over_it(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        github,
        environment,
        ..
    } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    let file = publication_files(&environment).remove(0);
    std::fs::write(&file, "{ this is not a history").unwrap();
    let (mut app, handle) = restart(cx, &environment);
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let problem = label_of(window, "proofread-history-problem").unwrap();
        assert!(
            problem.contains("cannot be read") && problem.contains("writes nothing over it"),
            "{problem}"
        );
        assert!(
            window.try_find("proofread-history-empty").is_none(),
            "not shown as empty"
        );
    })
    .unwrap();
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    put_back(&mut app, handle, "finding-2");
    press(&mut app, handle, "ctrl-alt-s");
    app.run_until_parked();
    app.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("proofread-submission").is_none());
        let notice = label_of(window, "proofread-finding-notice").unwrap();
        assert!(notice.contains("cannot be read"), "{notice}");
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "{ this is not a history"
    );
    assert_eq!(github.review_posts().len(), 1);
}

#[gpui_kit::test]
fn the_history_fits_the_window_at_the_common_and_the_smallest_sizes(cx: &mut TestAppContext) {
    let reviewer = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    let handle = reviewer.handle();
    // The draft panel is not part of what is measured.
    click(cx, handle, "proofread-draft-toggle");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-draft-panel").is_none()
    });
    for (width, height) in [(1366., 768.), (640., 480.)] {
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
        );
        open_history(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let viewport = window.viewport_size();
            let dialog = window.find("dialog").bounds();
            assert!(
                dialog.right() <= viewport.width && dialog.bottom() <= viewport.height,
                "the history fits the window: {dialog:?} in {viewport:?}"
            );
            assert!(window.find("proofread-history-close").visible());
            // The history is a dialog, never a permanent row: at the common
            // size the diff keeps at least half the window.
            if width > 1000. {
                assert!(window.find("diff-body").bounds().size.height >= viewport.height / 2.);
            }
        })
        .unwrap();
        close_history(cx, handle);
    }
}

// ---------------------------------------------------------------------------
// The decisive journey, with its restart
// ---------------------------------------------------------------------------

/// The pull request with a second file that changes in two separate places, so
/// a reading position can be a particular change.
fn two_change_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.files[1] = PrFile {
        path: "docs/notes.md",
        previous: None,
        status: "modified",
        old: Some("a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n"),
        new: Some("A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nL\n"),
    };
    pull
}

/// The text in the handoff dialog's preview field.
fn handoff_preview(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Handoff preview"))
        .and_then(|input| input.value().map(str::to_owned))
        .unwrap_or_default()
}

/// What shows where the reviewer is reading: the file and the change.
fn reading_position(window: &gpui_kit::Window) -> (Option<String>, Option<String>) {
    (
        label_of(window, "proofread-file-indicator"),
        label_of(window, "proofread-change-indicator"),
    )
}

#[gpui_kit::test]
fn the_whole_journey_survives_a_restart_with_both_originals_the_history_coverage_and_place(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([two_change_pull_request()]);
    let Reviewer {
        github,
        handle,
        environment,
        ..
    } = reviewer(cx, github, None);

    // Read: the first file is marked reviewed by hand, which moves on to the
    // second file, where the reviewer goes on to its second change.
    write_line(cx, handle, FIRST);
    press(cx, handle, "r");
    press(cx, handle, "n");
    write_line(cx, handle, SECOND);
    let (coverage, position) = cx
        .update_window(handle, |_, window, _| {
            (
                label_of(window, "proofread-coverage-total").expect("coverage is shown"),
                reading_position(window),
            )
        })
        .unwrap();
    assert!(coverage.contains("1 by you, manually"), "{coverage}");
    assert_eq!(position.0.as_deref(), Some("File 2 of 2"), "{position:?}");
    let second_change = position.1.clone().expect("a change position");
    assert!(second_change.contains('2'), "{second_change}");

    // The first finding goes to GitHub, the second to a handoff.
    show_draft(cx, handle);
    leave_out(cx, handle, "finding-2");
    click(cx, handle, "proofread-draft-handoff/finding-1");
    prepare(cx, handle, "comment", Some("One question."));
    preview(cx, handle);
    confirm(cx, handle);
    close_dialog(cx, handle);

    // GitHub received only the first, at the pinned head.
    let writes = github.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(
        posted(&github).remove(0),
        serde_json::json!({
            "commit_id": HEAD_SHA,
            "event": "COMMENT",
            "body": "One question.",
            "comments": [{"path": "src/lib.rs", "line": 2, "side": "RIGHT", "body": FIRST}],
        })
    );
    assert!(!everything_received(&github).contains("needs an owner"));

    // The handoff has only the second finding and names the revisions.
    press(cx, handle, "ctrl-alt-e");
    settle_until(cx, handle, |window| {
        handoff_preview(window).contains(SECOND)
    });
    cx.update_window(handle, |_, window, _| {
        let text = handoff_preview(window);
        for wanted in [SECOND, "docs/notes.md", BASE_SHA, HEAD_SHA] {
            assert!(text.contains(wanted), "{wanted:?}:\n{text}");
        }
        for unwanted in [FIRST, "One question."] {
            assert!(!text.contains(unwanted), "{unwanted:?}:\n{text}");
        }
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-handoff").is_none()
    });
    let writes_before_restart = github.writes().len();

    // Close and open a new window over the same state directory.
    let mut app = cx.new_app();
    let (reopened, view) = open(&mut app, &environment);
    connect_account(&mut app, &view);
    settle_until(&mut app, reopened, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-draft-toggle").is_some()
    });

    // The reading position and coverage are as they were left.
    app.update_window(reopened, |_, window, _| {
        assert_eq!(
            reading_position(window),
            position,
            "the same file and change"
        );
        assert_eq!(
            label_of(window, "proofread-coverage-total").as_deref(),
            Some(coverage.as_str())
        );
    })
    .unwrap();

    // Both private originals, word for word, with where each stands.
    show_draft(&mut app, reopened);
    app.update_window(reopened, |_, window, _| {
        let first = draft_row(window, FIRST);
        let second = draft_row(window, SECOND);
        assert!(first.contains("Sent to GitHub on 20"), "{first}");
        assert!(
            first.contains("at head 9f8e7d6 (src/lib.rs, line 2)"),
            "{first}"
        );
        assert!(
            first.contains("Not selected: already sent to GitHub"),
            "the sent finding is no longer selected for the forge: {first}"
        );
        assert!(second.contains("Private: never sent"), "{second}");
        assert!(second.contains("Selected for the handoff"), "{second}");
    })
    .unwrap();
    let on_disk = draft_text(&environment);
    for words in [FIRST, SECOND] {
        assert!(on_disk.contains(words), "{words} is kept word for word");
    }

    // The publication history shows the first as sent against that head.
    open_history(&mut app, reopened);
    app.update_window(reopened, |_, window, _| {
        assert!(says(window, "✓ Sent to GitHub · confirmed by GitHub · 20"));
        assert!(says(
            window,
            &format!("Verdict: Comment · head {HEAD_SHA} · base {BASE_SHA}")
        ));
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
    })
    .unwrap();
    close_history(&mut app, reopened);

    // The restart sent nothing.
    assert_eq!(
        github.writes().len(),
        writes_before_restart,
        "no request was made by the restart"
    );
    assert_eq!(github.review_posts().len(), 1);
}

// ---------------------------------------------------------------------------
// The line selected for a finding belongs to the file it was made in
// ---------------------------------------------------------------------------

/// The pull request whose second file adds three lines in one change.
fn three_line_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.files[1].new = Some("# Reader notes\nsecond line\nthird line\n");
    pull
}

fn finding_notice(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-finding-notice")
}

#[gpui_kit::test]
fn a_line_selected_in_one_file_is_not_carried_to_another(cx: &mut TestAppContext) {
    let reviewer = reviewer(cx, GitHub::serving([three_line_pull_request()]), None);
    let handle = reviewer.handle();
    // Choose a line of the first file by clicking its line number.
    cx.update_window(handle, |_, window, cx| {
        let number = window
            .find_all_by_label("Select Modified line 2")
            .into_iter()
            .find(|element| element.visible())
            .expect("the line number of the changed line");
        let center = number.bounds().center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Moving to the next file leaves that selection behind: the same command
    // selects a line of the file on screen instead of opening an editor about
    // the file left.
    press(cx, handle, "]");
    press(cx, handle, "ctrl-alt-l");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finding-editor").is_none(),
            "no finding is being written about the file that was left"
        );
        let notice = finding_notice(window).expect("the selection is described");
        assert!(
            notice.starts_with("Selected line 1 of docs/notes.md."),
            "{notice}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_selection_hint_describes_the_lines_that_are_selected_now(cx: &mut TestAppContext) {
    let reviewer = reviewer(cx, GitHub::serving([three_line_pull_request()]), None);
    let handle = reviewer.handle();
    press(cx, handle, "]");
    press(cx, handle, "ctrl-alt-l");
    press(cx, handle, "shift-down");
    cx.update_window(handle, |_, window, _| {
        let notice = finding_notice(window).expect("the selection is described");
        assert!(
            notice.starts_with("Selected lines 1 to 2 of docs/notes.md."),
            "the hint follows the selection: {notice}"
        );
        assert!(notice.contains("on line 2"), "{notice}");
    })
    .unwrap();
    press(cx, handle, "shift-up");
    cx.update_window(handle, |_, window, _| {
        let notice = finding_notice(window).expect("the selection is described");
        assert!(
            notice.starts_with("Selected line 1 of docs/notes.md."),
            "{notice}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_update_that_takes_a_finding_out_of_the_selection_says_so_where_the_reviewer_decides(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    github.advance(rewritten_pull_request());
    update_review(cx, handle);

    // In the summary of the update.
    cx.update_window(handle, |_, window, _| {
        let summary = label_of(window, "proofread-update-summary").expect("the update summary");
        assert!(
            summary.contains(
                "1 finding in the GitHub review before the update is no longer placed and was \
                 left out of it"
            ) && summary.contains("FIRST: why are there two readers"),
            "{summary}"
        );
    })
    .unwrap();

    // And in the submission dialog, until it has been seen.
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let narrowed = label_of(window, "proofread-submission-narrowed")
            .expect("the dialog says the selection was narrowed");
        assert!(
            narrowed.contains("no longer placed and was left out of it")
                && narrowed.contains("FIRST: why are there two readers"),
            "{narrowed}"
        );
    })
    .unwrap();
    close_dialog(cx, handle);
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-submission-narrowed").is_none(),
            "said once the reviewer has seen it"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_server_error_on_submit_is_said_in_one_clear_sentence_with_its_status(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    github.reject_reviews_with(500, "Server Error");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some("Please look."));
    preview(cx, handle);
    confirm(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-submission-outcome").unwrap();
        assert!(
            outcome.contains(
                "GitHub answered with an error (HTTP 500). It said: Server Error. Your summary"
            ),
            "the forge's words end with a stop before what follows: {outcome}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn ctrl_q_does_not_discard_a_finding_that_is_still_being_typed(cx: &mut TestAppContext) {
    let Reviewer {
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    press(cx, handle, "ctrl-alt-l");
    press(cx, handle, "ctrl-alt-l");
    type_text(cx, handle, "Half a thought");
    press(cx, handle, "ctrl-q");
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        1,
        "quitting is held back by words nothing has saved"
    );
    cx.update_window(handle, |_, window, _| {
        let input = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Finding text"))
            .expect("the finding editor is still open");
        assert_eq!(input.value(), Some("Half a thought"));
        assert!(
            label_of(window, "proofread-finding-problem")
                .expect("the editor says why the close waits")
                .contains("not saved yet")
        );
    })
    .unwrap();
    // Saving the words lets the quit go on, without asking again.
    cx.update_window(handle, |_, window, cx| window.press("ctrl-enter", cx))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !cx.windows().is_empty() && std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        cx.windows().is_empty(),
        "the quit went on once the words were saved"
    );
}

#[gpui_kit::test]
fn a_sent_finding_is_called_the_private_original_beside_the_copy_that_was_sent(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        handle,
        environment: _environment,
        ..
    } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    press(cx, handle, "escape");
    press(cx, handle, "[");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finding/finding-1").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let card = label_of(window, "proofread-finding/finding-1").unwrap();
        assert!(
            card.starts_with("Private original on line 2 of src/lib.rs"),
            "{card}"
        );
        assert!(card.contains("Sent to GitHub on 20"), "{card}");
        assert!(
            !card.contains("Private finding on"),
            "a finding is not called private beside a note that it was sent: {card}"
        );
    })
    .unwrap();
}
