//! UI integration tests: submit the selected findings and a verdict to a GitHub
//! pull request, through the real bundled GitHub plugin and a controlled local
//! endpoint.
//!
//! The tests drive the real window with physical keys and pointer, and assert
//! what the endpoint actually received: which requests, with which bodies. The
//! endpoint is the only thing standing in for GitHub; nothing here can reach
//! github.com.

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

mod support;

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
        let declared = "operations: [\"open\", \"threads\", \"reply\", \"revisions\", \"submit\"],";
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

struct Reviewer {
    github: GitHub,
    environment: Environment,
    handle: AnyWindowHandle,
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

/// Select a finding for GitHub with the pointer, from the shown draft.
fn select(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    click(cx, handle, &format!("proofread-draft-select/{id}"));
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
fn only_the_selected_finding_is_submitted_at_the_pinned_head_with_its_verdict(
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
                row.contains("Not selected for GitHub"),
                "a new finding is not selected, in words: {row}"
            );
        }
        assert!(
            label_of(window, "proofread-draft-heading")
                .unwrap()
                .contains("0 selected for GitHub")
        );
    })
    .unwrap();

    // Only the first goes to GitHub.
    select(cx, handle, "finding-1");
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        let first = rows.iter().find(|row| row.contains(FIRST)).unwrap();
        let second = rows.iter().find(|row| row.contains(SECOND)).unwrap();
        assert!(first.contains("Selected for GitHub"), "{first}");
        assert!(second.contains("Not selected for GitHub"), "{second}");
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

    // Both originals are still in the private draft, and neither is selected.
    cx.update_window(handle, |_, window, _| {
        let rows = labels_of(window, Role::ListItem);
        for words in [FIRST, SECOND] {
            let row = rows.iter().find(|row| row.contains(words)).expect("kept");
            assert!(row.contains("Not selected for GitHub"), "{row}");
        }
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
    select(cx, handle, "finding-1");
    select(cx, handle, "finding-2");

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
    select(cx, handle, "finding-1");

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
    select(cx, handle, "finding-1");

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
    select(cx, handle, "finding-1");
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
    select(cx, handle, "finding-1");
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
    select(cx, handle, "finding-1");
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
    select(cx, handle, "finding-1");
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
    select(cx, handle, "finding-1");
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
        assert!(row.contains("Selected for GitHub"), "kept selected: {row}");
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
    select(cx, handle, "finding-1");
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
    select(cx, handle, "finding-2");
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
            assert!(first.contains("Not selected for GitHub"), "{first}");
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
    // Select it with Tab and Enter.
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
    select(cx, handle, "finding-1");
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
