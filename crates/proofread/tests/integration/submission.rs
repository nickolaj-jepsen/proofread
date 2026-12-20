use std::path::{Path, PathBuf};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, MouseButton, Role, TestAppContext, VisualTestContext,
};
use proofread_extensions::ExtensionSources;

use crate::support;

use proofread_github_standin::{GitHub, PrFile, PullRequest, ReplyBehavior};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const OTHER_PR_URL: &str = "https://github.com/octo/proofread/pull/13";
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

fn other_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.number = 13;
    pull.title = "Another pull request";
    pull.head_ref = "another-reader";
    pull
}

/// The pull request after someone pushed to it: another head, and the library
/// grew a line above the one that was read.
fn pushed_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.head_sha = NEWER_HEAD_SHA;
    pull.files[0].new = Some("fn zero() {}\nfn one() {}\nfn two_reader() {}\n");
    pull
}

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

    fn with_github_operations(mut self, operations: &str) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        let main = bundled.join("github/main.js");
        let source = std::fs::read_to_string(&main).expect("the plugin source");
        let declared = "operations: [\"list\", \"open\", \"threads\", \"reply\", \"resolve\", \"react\", \"revisions\", \"commits\", \"submit\", \"pull\", \"account\"],";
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

fn open(
    cx: &mut TestAppContext,
    environment: &Environment,
) -> (AnyWindowHandle, Entity<proofread::Proofread>) {
    // Sending a review waits for the service on a thread of its own, which
    // wakes this window's task; the test scheduler accepts a wake from another
    // thread once parking is allowed, as for any test that mixes in real I/O.
    cx.executor().allow_parking();
    cx.update(proofread::init);
    let store =
        proofread::StateStore::at(environment.directory.path().join("state/workspace.json"));
    let (handle, view) = support::open_app(
        cx,
        support::Entry::State(environment.sources(), Some(store)),
    );
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (handle, view)
}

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

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    if [
        "proofread-finish-send",
        "proofread-finish-handoff-copy",
        "proofread-finish-done",
        "proofread-finish-review",
    ]
    .contains(&id)
    {
        support::settle_main_button(cx, handle);
    }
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

fn finding_text(window: &gpui_kit::Window) -> gpui_kit::test::ElementSnapshot {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Finding text"))
        .expect("the finding's text field")
}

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

/// Keep the whole `Reviewer` bound for the test's duration
/// (`let reviewer = reviewer(..)`, then `reviewer.handle()`); destructuring it
/// into `handle` and `..` drops the directory at once.
struct Reviewer {
    github: GitHub,
    environment: Environment,
    handle: AnyWindowHandle,
}

impl Reviewer {
    fn handle(&self) -> AnyWindowHandle {
        self.handle
    }
}

fn connect_account(cx: &mut TestAppContext, view: &Entity<proofread::Proofread>) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.keep_forge_account_unchecked("github", TOKEN)
        })
    })
    .expect("keep the account");
}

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
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-write-finding").is_some()
    });
}

fn write_line(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    press(cx, handle, "c");
    type_text(cx, handle, words);
    press(cx, handle, "secondary-enter");
}

fn write_with(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, words: &str) {
    if key == "whole change" {
        support::write_finding_on(cx, handle, 2);
        cx.run_until_parked();
    } else {
        press(cx, handle, key);
    }
    type_text(cx, handle, words);
    press(cx, handle, "secondary-enter");
}

fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-findings-tab").is_some()
    });
}

fn leave_out(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    let open = cx
        .update_window(handle, |_, window, _| {
            window.try_find("proofread-finish").is_some()
        })
        .unwrap();
    if !open {
        begin_submission(cx, handle);
    }
    click(cx, handle, &format!("proofread-finish-tick/{id}"));
}

fn is_ticked(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> Option<bool> {
    let open = cx
        .update_window(handle, |_, window, _| {
            window.try_find("proofread-finish").is_some()
        })
        .unwrap();
    if !open {
        begin_submission(cx, handle);
    }
    let ticked = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-tick/{id}"))
                .and_then(|tick| tick.checked())
        })
        .unwrap();
    if !open {
        close_dialog(cx, handle);
    }
    ticked
}

fn is_held_back(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> bool {
    begin_submission(cx, handle);
    let held = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-again/{id}"))
                .is_some()
                && window
                    .try_find(format!("proofread-finish-tick/{id}"))
                    .is_none()
        })
        .unwrap();
    close_dialog(cx, handle);
    held
}

fn put_back(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    let open = cx
        .update_window(handle, |_, window, _| {
            window.try_find("proofread-finish").is_some()
        })
        .unwrap();
    if !open {
        begin_submission(cx, handle);
    }
    let again = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-again/{id}"))
                .is_some()
        })
        .unwrap();
    let target = if again {
        format!("proofread-finish-again/{id}")
    } else {
        format!("proofread-finish-tick/{id}")
    };
    scroll_panel_to(cx, handle, &target);
    click(cx, handle, &target);
}

fn scroll_panel_to(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    for _ in 0..40 {
        let seen = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find(id.to_owned())
                    .is_some_and(|el| el.visible())
            })
            .unwrap();
        if seen {
            return;
        }
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "proofread-finish-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(-120.),
                )),
                cx,
            );
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn toggle_raw_request(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    click(cx, handle, "proofread-finish-more");
    cx.update_window(handle, |_, window, cx| {
        window.within("popup-menu").click(0usize, cx);
        window.render_frame(cx);
    })
    .expect("choose the raw request");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn begin_submission(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
}

fn choose(cx: &mut TestAppContext, handle: AnyWindowHandle, verdict: &str) {
    click(cx, handle, &format!("proofread-finish-verdict/{verdict}"));
}

fn write_summary(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let center = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Summary of the review"))
            .expect("the summary field")
            .bounds()
            .center();
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    })
    .expect("click the summary");
    type_text(cx, handle, words);
}

/// Let the pause after typing pass, and wait until the panel shows the request
/// the provider prepared, or says why there is none.
fn preview(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
            || window.try_find("proofread-finish-outcome").is_some()
            || window.try_find("proofread-finish-problem").is_some()
            || window
                .try_find("proofread-finish-no-account-text")
                .is_some()
    });
}

fn confirm(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
            || window.try_find("proofread-finish-outcome").is_some()
    });
}

fn posted(github: &GitHub) -> Vec<serde_json::Value> {
    github
        .review_posts()
        .iter()
        .map(|request| serde_json::from_str(request.body.as_deref().unwrap()).unwrap())
        .collect()
}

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
fn only_the_ticked_findings_are_sent_at_the_pinned_head_with_the_verdict(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let coverage = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-files-coverage")
        })
        .unwrap();

    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    press(cx, handle, "[");
    write_line(cx, handle, SECOND);

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        for (id, words) in [("finding-1", FIRST), ("finding-2", SECOND)] {
            let row = label_of(window, &format!("proofread-finish-finding/{id}")).unwrap();
            assert!(row.contains(words), "the finding in full: {row}");
            assert_eq!(
                window.find(format!("proofread-finish-tick/{id}")).checked(),
                Some(true),
                "a new finding is ticked without any action"
            );
        }
    })
    .unwrap();

    click(cx, handle, "proofread-finish-tick/finding-2");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").checked(),
            Some(true)
        );
        assert_eq!(
            window.find("proofread-finish-tick/finding-2").checked(),
            Some(false)
        );
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict"),
            "no verdict is preselected"
        );
        assert_eq!(
            label_of(window, "proofread-finish-blocked").as_deref(),
            Some("Choose a verdict first."),
            "the send control says why"
        );
        assert_eq!(
            window.find("proofread-finish-send").disabled(),
            Some(true),
            "nothing can be sent without a verdict"
        );
    })
    .unwrap();
    press(cx, handle, "secondary-shift-enter");
    assert!(github.writes().is_empty());

    choose(cx, handle, "comment");
    write_summary(cx, handle, "Two questions below.");
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-ready").is_some(),
            "the request is prepared: {:?}",
            [
                "proofread-finish-preparing",
                "proofread-finish-problem",
                "proofread-finish-outcome",
                "proofread-finish-blocked"
            ]
            .map(|id| (id, label_of(window, id)))
        );
    })
    .unwrap();
    assert!(
        github.writes().is_empty(),
        "nothing is sent before the reviewer sends: {:?}",
        github.writes()
    );

    cx.update_window(handle, |_, window, _| {
        let account = label_of(window, "proofread-finish-account").unwrap();
        assert!(account.contains("grace"), "who it is posted as: {account}");
        assert!(
            account.contains("octo/proofread#12") && account.contains(HEAD_SHA),
            "the pull request and the full head: {account}"
        );
        assert_eq!(
            label_of(window, "proofread-finish-lines").as_deref(),
            Some("Comments on lines · 1 of 2")
        );
        assert_eq!(
            label_of(window, "proofread-finish-finding/finding-1").unwrap(),
            format!("src/lib.rs · line 2 · modified side: {FIRST}"),
            "the comment as it will be sent"
        );
        assert_eq!(
            window.find("proofread-finish-send").label(),
            Some("Comment · 1 finding"),
            "the send button names the verdict and the count"
        );
        assert_ne!(window.find("proofread-finish-send").disabled(), Some(true));
        assert!(window.try_find("proofread-finish-blocked").is_none());
    })
    .unwrap();

    toggle_raw_request(cx, handle);
    let raw = cx
        .update_window(handle, |_, window, _| {
            label_of(window, "proofread-finish-raw").unwrap()
        })
        .unwrap();
    assert!(
        raw.starts_with("POST ") && raw.contains(REVIEWS_PATH),
        "{raw}"
    );

    confirm(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-accepted").as_deref(),
            Some("Your private findings are kept. See the publication history for exactly what was sent."),
            "the receipt says what the finished state means, and no more"
        );
        assert!(
            says(window, "pullrequestreview-7000"),
            "the exact record, its address included, is the publication history's: {:?}",
            all_labels(window)
        );
    })
    .unwrap();

    let writes = github.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].method, "POST");
    assert_eq!(writes[0].target, REVIEWS_PATH);
    assert_eq!(
        writes[0].authorization.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    assert!(
        raw.ends_with(writes[0].body.as_deref().unwrap()),
        "the raw request shown is the request that was sent: {raw}"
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

    cx.update_window(handle, |_, window, _| {
        for id in ["finding-1", "finding-2"] {
            assert!(
                window
                    .try_find(format!("proofread-finish-finding/{id}"))
                    .is_none()
                    && window
                        .try_find(format!("proofread-finish-tick/{id}"))
                        .is_none()
                    && window
                        .try_find(format!("proofread-finish-again/{id}"))
                        .is_none(),
                "a sent review cannot be changed; {id} belongs to the next one"
            );
        }
        assert!(
            window.try_find("proofread-finish-already").is_none(),
            "no editable group stands in for the record"
        );
        assert!(
            says(window, "Comment as sent on src/lib.rs")
                && says(window, FIRST)
                && says(window, "Verdict: Comment"),
            "the history holds what was sent: {:?}",
            all_labels(window)
        );
        assert_eq!(
            support::findings_tab_label(window).as_deref(),
            Some("Findings · 2")
        );
        assert_eq!(
            label_of(window, "proofread-files-coverage"),
            coverage,
            "submitting changes no coverage mark"
        );
    })
    .unwrap();

    close_dialog(cx, handle);
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    confirm(cx, handle);
    let sent = posted(&github);
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1],
        serde_json::json!({"commit_id": HEAD_SHA, "event": "APPROVE"}),
        "nothing ticked, nothing resent"
    );
}

#[gpui_kit::test]
fn a_finding_still_being_written_holds_back_sending_and_is_not_lost(cx: &mut TestAppContext) {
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
        assert!(window.try_find("proofread-finish-ready").is_some());
        assert_ne!(window.find("proofread-finish-send").disabled(), Some(true));
        let intro = support::markdown::painted_under(window, "proofread-finish-account");
        assert!(
            intro.iter().any(|text| text.contains(&HEAD_SHA[..7]))
                && intro.iter().all(|text| !text.contains(HEAD_SHA)),
            "the intro shows the short revision: {intro:?}"
        );
    })
    .unwrap();

    // The reviewer starts a finding while the panel is open (the keyboard is
    // in the panel, so `c` is not the way in: the palette is): sending waits.
    support::run_command_via(cx, handle, "finding on the selected line");
    type_text(cx, handle, "Half a thought");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-composer").is_some());
        let why = label_of(window, "proofread-finish-blocked").unwrap();
        assert_eq!(why, "Save or close the open finding or reply first.");
        assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
    })
    .unwrap();
    press(cx, handle, "secondary-shift-enter");
    assert!(github.writes().is_empty(), "the chord sends nothing either");

    press(cx, handle, "secondary-enter");
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            support::findings_tab_label(window).as_deref(),
            Some("Findings · 1")
        );
        assert!(window.try_find("proofread-finish-blocked").is_none());
        assert_eq!(
            window.find("proofread-finish-send").label(),
            Some("Approve · 1 finding"),
            "the finding that was saved is ticked and in the request"
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn the_held_back_foot_leads_back_to_the_open_finding_with_its_words_intact(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        handle,
        github: _github,
        environment: _environment,
        ..
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    prepare(cx, handle, "approve", Some("A summary."));
    support::run_command_via(cx, handle, "finding on the selected line");
    type_text(cx, handle, "Half a thought");
    // The keyboard goes to the summary: the open finding is not where it is.
    write_summary(cx, handle, " More.");
    cx.update_window(handle, |_, window, _| {
        assert_ne!(finding_text(window).focused(), Some(true));
        assert_eq!(
            window.find("proofread-finish-goto-open").label(),
            Some("Go to open finding")
        );
    })
    .unwrap();
    click(cx, handle, "proofread-finish-goto-open");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(finding_text(window).focused(), Some(true));
        assert_eq!(finding_text(window).value(), Some("Half a thought"));
        assert!(
            window.try_find("proofread-finish").is_some(),
            "nothing closed"
        );
    })
    .unwrap();
    press(cx, handle, "secondary-enter");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-goto-open").is_none(),
            "no open finding, no way back to it"
        );
    })
    .unwrap();
}

fn prepare(cx: &mut TestAppContext, handle: AnyWindowHandle, verdict: &str, summary: Option<&str>) {
    begin_submission(cx, handle);
    choose(cx, handle, verdict);
    if let Some(summary) = summary {
        write_summary(cx, handle, summary);
    }
}

fn close_dialog(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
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
            label_of(window, "proofread-files-coverage")
        })
        .unwrap();

    prepare(cx, handle, "approve", None);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-blocked").is_none()
                || label_of(window, "proofread-finish-blocked")
                    .unwrap()
                    .contains("Preparing"),
            "nothing but the preparing stops an approval"
        );
        assert_eq!(
            label_of(window, "proofread-finish-none").as_deref(),
            Some("No findings. A verdict can be sent on its own.")
        );
    })
    .unwrap();
    preview(cx, handle);
    toggle_raw_request(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-finish-send").label(),
            Some("Approve"),
            "an approval names its verdict and no count"
        );
        let raw = label_of(window, "proofread-finish-raw").unwrap();
        assert!(
            raw.ends_with(&format!(
                "{{\"commit_id\":\"{HEAD_SHA}\",\"event\":\"APPROVE\"}}"
            )),
            "no body and no comments: {raw}"
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
    confirm(cx, handle);
    close_dialog(cx, handle);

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
            let blocked = label_of(window, "proofread-finish-blocked").unwrap();
            assert!(
                blocked.starts_with(&format!("{words} needs a summary or a finding")),
                "{blocked}"
            );
            assert_eq!(
                window.find("proofread-finish-send").disabled(),
                Some(true),
                "the send button is unavailable, and the reason is shown"
            );
        })
        .unwrap();
        press(cx, handle, "secondary-shift-enter");
        assert_eq!(
            github.received().len(),
            asked,
            "refused before GitHub is asked anything"
        );
        write_summary(cx, handle, summary);
        preview(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-finish-blocked").is_none());
        })
        .unwrap();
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
            label_of(window, "proofread-files-coverage"),
            coverage,
            "a verdict marks no file reviewed and unmarks none"
        );
    })
    .unwrap();
}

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
    write_with(cx, handle, "whole change", "GENERAL: split this up.");
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_with(cx, handle, "shift-c", "FILE: this file needs a header.");
    show_draft(cx, handle);

    prepare(cx, handle, "request-changes", Some("Some changes please."));
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-body-group").as_deref(),
            Some("Added to the review body · 2")
        );
        assert!(
            window.try_find("proofread-finish-lines").is_none(),
            "no finding is a comment on a line"
        );
        assert_eq!(
            label_of(window, "proofread-finish-body-note").unwrap(),
            "GitHub attaches comments to lines only, so a finding on a file or on the whole \
             change is added to the review body.",
            "the panel says why they are in the body"
        );
        assert_eq!(
            label_of(window, "proofread-finish-finding/finding-1").unwrap(),
            "the whole comparison: GENERAL: split this up."
        );
        assert_eq!(
            label_of(window, "proofread-finish-finding/finding-2").unwrap(),
            "file src/lib.rs: FILE: this file needs a header."
        );
        assert_eq!(
            window.find("proofread-finish-send").label(),
            Some("Request changes · 2 findings")
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
    confirm(cx, handle);

    let sent = posted(&github);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0],
        serde_json::json!({
            "commit_id": HEAD_SHA,
            "event": "REQUEST_CHANGES",
            "body": "Some changes please.\n\nGENERAL: split this up.\n\nOn the file `src/lib.rs`:\nFILE: this file needs a header.",
        }),
        "the body the panel described, with no comment on any line"
    );
}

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
    close_dialog(cx, handle);
    assert!(github.writes().is_empty(), "cancelling sends nothing");

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict")
        );
        assert_eq!(summary_of(window), "Kept for later.");
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").checked(),
            Some(true)
        );
    })
    .unwrap();
    click(cx, handle, "proofread-finish-close");
    assert!(github.writes().is_empty());
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-finish").is_none());
    })
    .unwrap();

    prepare(cx, handle, "comment", None);
    preview(cx, handle);
    press(cx, handle, "secondary-shift-enter");
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
    });
    assert_eq!(github.writes().len(), 1, "{:?}", github.writes());
    assert_eq!(github.review_posts().len(), 1);
}

#[gpui_kit::test]
fn a_sent_review_is_a_finished_state_with_done_and_another_review_on_purpose(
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
    prepare(cx, handle, "request-changes", Some("Please look."));
    preview(cx, handle);

    cx.update_window(handle, |_, window, _| {
        let account = label_of(window, "proofread-finish-account").expect("the account line");
        assert!(
            account.starts_with("Posts to octo/proofread#12 as grace"),
            "{account}"
        );
        assert!(account.contains(HEAD_SHA), "{account}");
        assert_eq!(
            account,
            format!("Posts to octo/proofread#12 as grace, at {HEAD_SHA}"),
            "the label names the full revision"
        );
        assert!(
            label_of(window, "proofread-finish-ready").is_some(),
            "the request is prepared"
        );
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review")
        );
    })
    .unwrap();

    confirm(cx, handle);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Changes requested \u{b7} 1 comment"),
            "the heading is what happened, not the form's name"
        );
        assert_eq!(
            label_of(window, "proofread-finish-accepted").as_deref(),
            Some("Your private findings are kept. See the publication history for exactly what was sent."),
            "the receipt is short and points at the record"
        );
        assert!(
            window
                .try_find("proofread-finish-history-heading")
                .is_some(),
            "the publication history stays in the panel"
        );
        assert!(
            says(window, "pullrequestreview-"),
            "the history names the review it became: {:?}",
            all_labels(window)
        );
        assert!(window.try_find("proofread-finish-verdict-label").is_none());
        assert!(
            window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .all(|input| input.label() != Some("Summary of the review")),
            "the summary field is gone"
        );
        assert!(window.try_find("proofread-finish-send").is_none());
        assert!(
            window
                .find("proofread-finish-done")
                .label()
                .is_some_and(|label| label.starts_with("Done: close Finish review")),
            "{:?}",
            window.find("proofread-finish-done").label()
        );
        assert!(window.find("proofread-finish-done").visible());
        assert!(
            window
                .find("proofread-finish-another")
                .label()
                .is_some_and(|label| label.starts_with("Start another review")),
            "{:?}",
            window.find("proofread-finish-another").label()
        );
        assert!(
            window
                .find("proofread-finish-view-review")
                .label()
                .is_some_and(|label| label
                    .starts_with("Open the sent review: https://github.com/octo/proofread/pull/12")),
            "{:?}",
            window.find("proofread-finish-view-review").label()
        );
    })
    .unwrap();

    press(cx, handle, "2");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-finish-accepted").is_some());
        assert!(window.try_find("proofread-finish-verdict-label").is_none());
    })
    .unwrap();

    let before = github.writes().len();
    cx.update_window(handle, |_, window, cx| {
        let verdict = support::command_label(window, cx, "Verdict: Approve", "verdict-approve");
        assert!(
            verdict.as_deref().is_some_and(|label| label.contains(
                "Unavailable: This review was sent. Start another review to choose a new verdict."
            )),
            "{verdict:?}"
        );
        let send = support::command_label(window, cx, "Send the review", "send-review");
        assert!(
            send.as_deref()
                .is_some_and(|label| label.contains("Unavailable: This review was sent.")),
            "{send:?}"
        );
        assert!(window.try_find("proofread-finish-accepted").is_some());
    })
    .unwrap();
    assert_eq!(github.writes().len(), before, "the palette sends nothing");

    click(cx, handle, "proofread-finish-another");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-verdict-label").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review")
        );
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict"),
            "nothing is chosen for the reviewer"
        );
        assert_eq!(summary_of(window), "");
        assert!(window.try_find("proofread-finish-accepted").is_none());
        assert_eq!(
            label_of(window, "proofread-finish-blocked").as_deref(),
            Some("Choose a verdict first.")
        );
    })
    .unwrap();
    assert_eq!(
        github.writes().len(),
        before,
        "starting another sends nothing"
    );

    choose(cx, handle, "comment");
    write_summary(cx, handle, "Second look.");
    preview(cx, handle);
    type_text(cx, handle, " Now.");
    cx.update_window(handle, |_, window, _| {
        let why = label_of(window, "proofread-finish-blocked").unwrap();
        assert!(why.contains("out of date"), "{why}");
    })
    .unwrap();
    press(cx, handle, "secondary-shift-enter");
    assert_eq!(
        github.review_posts().len(),
        1,
        "a stale preview is not sent"
    );
    preview(cx, handle);
    confirm(cx, handle);
    assert_eq!(github.review_posts().len(), 2, "a second, separate review");
    let sent = posted(&github);
    assert_eq!(
        sent[1],
        serde_json::json!({"commit_id": HEAD_SHA, "event": "COMMENT", "body": "Second look. Now."}),
        "the finding the first review sent is not sent again"
    );

    click(cx, handle, "proofread-finish-done");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-file-indicator").is_some());
    })
    .unwrap();

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review")
        );
        assert!(window.try_find("proofread-finish-accepted").is_none());
        assert_eq!(
            label_of(window, "proofread-finish-history-heading").as_deref(),
            Some("Publication history \u{b7} 2")
        );
    })
    .unwrap();
    close_dialog(cx, handle);
}

#[gpui_kit::test]
fn an_older_unresolved_record_settles_under_the_receipt_without_editing_or_sending(
    cx: &mut TestAppContext,
) {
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
    let older = records(&environment)[0]["id"].as_str().unwrap().to_owned();

    let (mut app, handle) = restart(cx, &environment);
    github.on_review(ReplyBehavior::Accept);
    show_draft(&mut app, handle);
    prepare(&mut app, handle, "comment", Some("Second look."));
    preview(&mut app, handle);
    confirm(&mut app, handle);
    assert_eq!(github.review_posts().len(), 2);
    app.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-finish-accepted").is_some());
    })
    .unwrap();

    open_history(&mut app, handle);
    let writes = github.writes().len();
    let received = github.received().len();
    let draft = draft_text(&environment);
    click(
        &mut app,
        handle,
        &format!("proofread-finish-history-not-on-github/{older}"),
    );

    assert_eq!(records(&environment)[0]["state"], "not-submitted");
    assert_eq!(records(&environment)[0]["settled_by"], "reviewer");
    assert_eq!(draft_text(&environment), draft, "the draft is unchanged");
    assert_eq!(
        github.writes().len(),
        writes,
        "setting the record sends nothing"
    );
    assert_eq!(
        github.received().len(),
        received,
        "settling prepares no request"
    );
    app.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Commented \u{b7} review submitted"),
            "the receipt is not erased"
        );
        assert!(window.try_find("proofread-finish-accepted").is_some());
        assert!(window.try_find("proofread-finish-verdict-label").is_none());
        assert!(window.try_find("proofread-finish-send").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_review_sent_before_another_opened_settles_in_its_own_history_and_not_the_one_on_screen(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request(), other_pull_request()]);
    // The endpoint reads the post and closes the connection without answering:
    // the review is on its way while its outcome is not known. The close is
    // held back so the post and the other review can both be seen first.
    github.on_review(ReplyBehavior::Drop);
    let held = github.hold_next_review();
    let Reviewer {
        github,
        environment,
        handle,
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    prepare(cx, handle, "comment", Some("Please look."));
    preview(cx, handle);

    // Confirm and wait until the review is really at the forge and the attempt
    // is written down as on its way, before anything about another review
    // happens.
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |_| {
        github.review_posts().len() == 1
            && !publication_files(&environment).is_empty()
            && records(&environment)
                .first()
                .is_some_and(|record| record["state"] == "pending")
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(OTHER_PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-write-finding").is_some()
    });

    held.release();

    settle_until(cx, handle, |_| {
        if publication_files(&environment).is_empty() {
            return false;
        }
        records(&environment)
            .first()
            .is_some_and(|record| record["state"] != "pending")
    });
    let settled = records(&environment);
    assert_eq!(settled.len(), 1, "one post, one attempt: {settled:?}");
    assert_eq!(settled[0]["state"], "not-confirmed");
    assert!(
        settled[0]["address"]
            .as_str()
            .is_some_and(|address| address.ends_with("/pull/12")),
        "the record still names the review it was sent from: {:?}",
        settled[0]
    );
    assert_eq!(github.review_posts().len(), 1, "nothing is resent");
    cx.update_window(handle, |_, window, _| {
        assert!(
            !says(window, "Not confirmed"),
            "the other review is not told of the first one's uncertain outcome: {:?}",
            all_labels(window)
        );
        assert_eq!(
            support::findings_tab_label(window).as_deref(),
            Some("Findings \u{b7} 0"),
            "the other review's draft is untouched"
        );
    })
    .unwrap();

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-accepted").is_none(),
            "the other review has no receipt: {:?}",
            all_labels(window)
        );
        assert!(window.try_find("proofread-finish-verdict-label").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_accepted_review_is_held_while_another_is_opened_and_settles_only_in_its_own_history(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request(), other_pull_request()]);
    // The endpoint accepts the review and records it, and holds the answer:
    // the review is on the forge while the sender has not been told so.
    let held = github.hold_next_review();
    let Reviewer {
        github,
        environment,
        handle,
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    prepare(cx, handle, "comment", Some("Please look."));
    preview(cx, handle);

    // Confirm. The attempt is written down before the request is made, and the
    // request is really at the forge, whose answer is still held: both are
    // true before anything about another review happens.
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |_| {
        github.review_posts().len() == 1
            && !publication_files(&environment).is_empty()
            && records(&environment)
                .first()
                .is_some_and(|record| record["state"] == "pending")
    });
    assert_eq!(
        records(&environment)[0]["state"],
        "pending",
        "the attempt is written down and waiting"
    );
    assert_eq!(github.review_posts().len(), 1, "the post has arrived");

    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(OTHER_PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-review-title").as_deref() == Some("Another pull request")
            && window.try_find("proofread-file-indicator").is_some()
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-title").as_deref(),
            Some("Another pull request"),
            "the other review is what is on screen"
        );
        assert_eq!(
            support::findings_tab_label(window).as_deref(),
            Some("Findings \u{b7} 0"),
            "the other review has none of the first one's findings"
        );
        assert!(
            !says(window, "pullrequestreview-7000") && !says(window, "Not confirmed"),
            "nothing of the first review is said in the other: {:?}",
            all_labels(window)
        );
    })
    .unwrap();
    assert_eq!(
        records(&environment)[0]["state"],
        "pending",
        "the held answer has not settled anything"
    );
    assert_eq!(github.review_posts().len(), 1, "nothing is sent while held");

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-accepted").is_none(),
            "the other review has no receipt: {:?}",
            all_labels(window)
        );
        assert!(window.try_find("proofread-finish-verdict-label").is_some());
        assert_eq!(
            label_of(window, "proofread-finish-blocked").as_deref(),
            Some("Choose a verdict first."),
            "the other review has nothing chosen and nothing to send"
        );
    })
    .unwrap();

    held.release();
    settle_until(cx, handle, |_| {
        records(&environment)
            .first()
            .is_some_and(|record| record["state"] != "pending")
    });

    let settled = records(&environment);
    assert_eq!(settled.len(), 1, "one post, one attempt: {settled:?}");
    assert_eq!(settled[0]["state"], "confirmed");
    assert_eq!(settled[0]["review_id"], "7000");
    assert!(
        settled[0]["address"]
            .as_str()
            .is_some_and(|address| address.ends_with("/pull/12")),
        "the record still names the review it was sent from: {:?}",
        settled[0]
    );
    assert_eq!(github.review_posts().len(), 1, "nothing is sent again");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-title").as_deref(),
            Some("Another pull request"),
            "the other review is still the one on screen"
        );
        assert!(
            !says(window, "pullrequestreview-7000") && !says(window, "Not confirmed"),
            "nothing of the first review is said in the other: {:?}",
            all_labels(window)
        );
        assert!(
            window.try_find("proofread-finish-accepted").is_none(),
            "the other review's Finish never claims the first one's send: {:?}",
            all_labels(window)
        );
        assert_eq!(
            support::findings_tab_label(window).as_deref(),
            Some("Findings \u{b7} 0"),
            "the other review's draft is untouched"
        );
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.press("secondary-shift-p", cx);
        window.render_frame(cx);
        window.input(PR_URL, cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-review-title").as_deref() == Some("Add the pull request reader")
    });
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-accepted").is_none(),
            "a new visit has no receipt of the earlier one: {:?}",
            all_labels(window)
        );
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict"),
            "the verdict is asked for again"
        );
        assert!(
            window.try_find("proofread-finish-tick/finding-1").is_none()
                && window
                    .try_find("proofread-finish-again/finding-1")
                    .is_some(),
            "the finding GitHub has is not in the next review by default: {:?}",
            all_labels(window)
        );
        assert!(
            !says(window, "Not confirmed"),
            "a confirmed review is not reported as uncertain on reopening"
        );
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1, "reopening sends nothing");
}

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
    press(cx, handle, "secondary-shift-u");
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
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);

    github.advance(pushed_pull_request());
    prepare(cx, handle, "comment", Some("About the reader."));
    preview(cx, handle);
    let outcome = cx
        .update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-finish-ready").is_none());
            assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
            label_of(window, "proofread-finish-outcome").unwrap()
        })
        .unwrap();
    assert!(
        outcome.contains(HEAD_SHA) && outcome.contains(NEWER_HEAD_SHA),
        "the old and the new head are named: {outcome}"
    );
    assert!(
        outcome.contains("Nothing was sent")
            && outcome.contains(&format!(
                "Update the review ({})",
                proofread_keys::written("Ctrl+Shift+U")
            )),
        "{outcome}"
    );
    assert!(github.writes().is_empty(), "nothing is posted");

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict: Comment")
        );
        assert_eq!(summary_of(window), "About the reader.");
        assert!(window.try_find("proofread-finish-update").is_some());
    })
    .unwrap();

    update_review(cx, handle);
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            summary_of(window),
            "About the reader.",
            "the summary survived the pause and the update"
        );
        assert_eq!(
            label_of(window, "proofread-finish-finding/finding-1").unwrap(),
            format!("src/lib.rs · line 3 · modified side · moved from line 2: {FIRST}")
        );
        assert!(
            label_of(window, "proofread-finish-account")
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
fn a_finding_on_several_lines_is_sent_as_one_comment_on_all_of_them_where_they_moved_to(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    press(cx, handle, "]");
    press(cx, handle, "enter");
    press(cx, handle, "down");
    press(cx, handle, "shift-up");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);

    github.advance(pushed_pull_request());
    update_review(cx, handle);
    // GitHub's diff that holds only the last of the lines is not enough.
    github.set_patch("src/lib.rs", Some("@@ -1,0 +3 @@\n+fn two_reader() {}"));
    prepare(cx, handle, "comment", Some("About the reader."));
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        for part in [
            "src/lib.rs lines 2\u{2013}3 (modified side",
            "not all of those lines are in GitHub's diff",
        ] {
            assert!(outcome.contains(part), "{part}: {outcome}");
        }
    })
    .unwrap();
    assert!(github.writes().is_empty(), "nothing is sent");
    close_dialog(cx, handle);

    github.set_patch("src/lib.rs", None);
    prepare_again(cx, handle);
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-finding/finding-1").unwrap(),
            format!(
                "src/lib.rs · lines 2\u{2013}3 · modified side · moved from lines 1\u{2013}2: {FIRST}"
            )
        );
    })
    .unwrap();
    confirm(cx, handle);
    assert_eq!(
        posted(&github)[0]["comments"],
        serde_json::json!([{
            "path": "src/lib.rs", "start_line": 2, "start_side": "RIGHT",
            "line": 3, "side": "RIGHT", "body": FIRST,
        }])
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            says(window, "src/lib.rs, lines 2\u{2013}3"),
            "the history says what it was sent on: {:?}",
            all_labels(window)
        );
    })
    .unwrap();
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
        assert!(window.try_find("proofread-finish-ready").is_some());
    })
    .unwrap();

    github.advance(pushed_pull_request());
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-outcome").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        assert!(
            outcome.contains(HEAD_SHA) && outcome.contains(NEWER_HEAD_SHA),
            "{outcome}"
        );
        assert!(window.try_find("proofread-finish-accepted").is_none());
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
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
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    github.advance(rewritten_pull_request());
    update_review(cx, handle);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(
            row.contains("not found in this review"),
            "the update released it, and the Findings tab says why: {row}"
        );
        assert!(
            window
                .try_find("proofread-findings-place/finding-1")
                .is_some()
                && window
                    .try_find("proofread-findings-keep/finding-1")
                    .is_some()
                && window
                    .try_find("proofread-findings-remove/finding-1")
                    .is_some(),
            "and offers its three ways out"
        );
    })
    .unwrap();
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
        assert!(
            row.contains("Cannot be sent") && row.contains("Place it on a line"),
            "listed with the reason: {row}"
        );
        assert!(
            window.try_find("proofread-finish-tick/finding-1").is_none(),
            "and with no tick"
        );
        assert!(label_of(window, "proofread-finish-narrowed").is_some());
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
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some("Have a look."));
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        for part in [
            "src/lib.rs line 2 (modified side, “FIRST: why are there two readers",
            "not in GitHub's diff of this pull request",
            "Nothing was sent",
            "it was not moved anywhere else",
        ] {
            assert!(outcome.contains(part), "{part}: {outcome}");
        }
        assert!(window.try_find("proofread-finish-ready").is_none());
    })
    .unwrap();
    assert!(github.writes().is_empty(), "nothing is sent");
    close_dialog(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(
            row.contains("line 2 of src/lib.rs"),
            "the finding is where it was: {row}"
        );
    })
    .unwrap();
    assert_eq!(
        is_ticked(cx, handle, "finding-1"),
        Some(true),
        "and still selected"
    );

    github.set_patch("src/lib.rs", Some(WIDE_PATCH));
    prepare_again(cx, handle);
    preview(cx, handle);
    confirm(cx, handle);
    assert_eq!(
        posted(&github)[0]["comments"],
        serde_json::json!([{"path": "src/lib.rs", "line": 2, "side": "RIGHT", "body": FIRST}])
    );
}

fn prepare_again(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    prepare(cx, handle, "approve", None);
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
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        for part in [
            "was not accepted and nothing was published",
            "HTTP 422",
            "Line could not be resolved",
            "summary, verdict and ticks are kept",
        ] {
            assert!(outcome.contains(part), "{part}: {outcome}");
        }
        assert!(window.try_find("proofread-finish-accepted").is_none());
        assert_eq!(summary_of(window), "Please look.");
    })
    .unwrap();
    assert_eq!(github.writes().len(), 1, "one attempt, no automatic retry");
    close_dialog(cx, handle);
    assert_eq!(
        is_ticked(cx, handle, "finding-1"),
        Some(true),
        "the finding stays selected"
    );
}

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
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        assert!(
            outcome.contains("Can not approve your own pull request"),
            "{outcome}"
        );
        assert!(outcome.contains("HTTP 422"), "{outcome}");
        assert!(window.try_find("proofread-finish-accepted").is_none());
        assert_eq!(summary_of(window), "Looks good.", "the summary is kept");
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict: Approve")
        );
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").checked(),
            Some(true),
            "the tick is kept"
        );
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1);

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
        assert!(window.try_find("proofread-finish-accepted").is_some());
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
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        assert!(outcome.contains("not known whether"), "{outcome}");
        assert!(
            outcome.contains(PR_URL),
            "it points at the pull request: {outcome}"
        );
        assert!(
            outcome.contains("does not send it again by itself"),
            "{outcome}"
        );
        assert!(window.try_find("proofread-finish-accepted").is_none());
        assert_eq!(summary_of(window), "Hello.");
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1, "never resent by itself");
    cx.update_window(handle, |_, window, _| {
        let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
        assert!(
            row.contains("An earlier attempt")
                && row.contains("may have reached GitHub")
                && window.try_find("proofread-finish-tick/finding-1").is_none()
                && window
                    .try_find("proofread-finish-again/finding-1")
                    .is_none(),
            "in the panel it is listed apart, with no tick, until the attempt is settled: {row}"
        );
        let group = label_of(window, "proofread-finish-not-confirmed").unwrap();
        assert_eq!(group, "Not confirmed · 1");
        let notice = label_of(window, "proofread-finish-not-confirmed-note").unwrap();
        assert!(
            notice.contains("may have reached GitHub")
                && notice.contains("Check the pull request first"),
            "{notice}"
        );
    })
    .unwrap();
    close_dialog(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Not confirmed"), "{row}");
    })
    .unwrap();
    assert_eq!(
        is_ticked(cx, handle, "finding-1"),
        None,
        "out of the selection until the attempt is settled"
    );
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
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-outcome").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
        assert!(
            outcome.contains("Couldn't reach GitHub") && outcome.contains("nothing was sent"),
            "{outcome}"
        );
        assert!(window.try_find("proofread-finish-accepted").is_none());
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn without_an_account_the_submission_says_so_and_keeps_everything(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url());
    let (handle, _view) = open(cx, &environment);
    open_pull_request(cx, handle);
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    prepare(cx, handle, "comment", Some("Anonymous so far."));
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let problem = label_of(window, "proofread-finish-no-account-text").unwrap();
        assert!(
            problem.contains("Not signed in to") && problem.contains("ticks are kept"),
            "{problem}"
        );
        assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
        assert_eq!(
            label_of(window, "proofread-finish-connect").as_deref(),
            Some("Connect your GitHub account…")
        );
        // A button's own label is not recorded as painted text, so the
        // check is that it is drawn.
        assert!(window.find("proofread-finish-connect").visible());
        assert_eq!(summary_of(window), "Anonymous so far.");
    })
    .unwrap();
    click(cx, handle, "proofread-finish-connect");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-account-token").is_some()
                || window.try_find("proofread-account-connect").is_some(),
            "the account is open in the settings"
        );
        assert!(
            window.try_find("proofread-finish").is_some(),
            "the panel stays where it was"
        );
    })
    .unwrap();

    type_text(cx, handle, TOKEN);
    click(cx, handle, "proofread-account-connect");
    preview(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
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
    press(cx, handle, "s");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-finish").is_some());
        assert!(window.try_find("proofread-finish-send").is_none());
        assert_eq!(
            window
                .within("proofread-finish-destinations")
                .find(0usize)
                .disabled(),
            Some(true)
        );
        let why = label_of(window, "proofread-finish-destination-reason").unwrap();
        assert!(
            why.contains("GitHub does not take reviews from Proofread"),
            "{why}"
        );
        assert!(window.try_find("proofread-finish-handoff-copy").is_some());
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn the_selection_and_the_summary_survive_a_restart(cx: &mut TestAppContext) {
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

    let mut restarted = cx.new_app();
    let (handle, _view) = open(&mut restarted, &environment);
    open_pull_request(&mut restarted, handle);
    begin_submission(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "A summary to keep\nacross a restart.");
            assert_eq!(
                window.find("proofread-finish-tick/finding-1").checked(),
                Some(false),
                "what was left out stays left out"
            );
            assert_eq!(
                window.find("proofread-finish-tick/finding-2").checked(),
                Some(true)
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
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);

    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    press(cx, handle, "2");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict: Approve")
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-finish-tick/finding-1");
        window.press("space", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").checked(),
            Some(false)
        );
        window.press("space", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    preview(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").checked(),
            Some(true)
        );
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").focused(),
            Some(true),
            "the focus is visible: the control that has it says so"
        );
    })
    .unwrap();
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
fn a_long_finding_scrolls_inside_the_panel_and_the_send_button_stays_on_screen(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let long = "a long line of review words, ".repeat(16);
    write_line(cx, handle, &long);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(768.)),
    );
    prepare(cx, handle, "comment", Some("Long."));
    preview(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let height = window.viewport_size().height;
        let diff = window.find("diff-body").bounds();
        let panel = window.find("proofread-finish").bounds();
        assert!(
            diff.size.height >= height / 2.,
            "the diff keeps half the window with the panel open"
        );
        assert!(
            diff.right() <= panel.left() + gpui_kit::px(1.),
            "beside the diff, not over it: {diff:?} and {panel:?}"
        );
        assert!(window.find("proofread-finish-send").visible());
    })
    .unwrap();
    close_dialog(cx, handle);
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
        let panel = window.find("proofread-finish").bounds();
        assert!(
            panel.right() <= viewport.width && panel.bottom() <= viewport.height,
            "the panel fits the window: {panel:?} in {viewport:?}"
        );
        assert!(
            window.find("proofread-finish-send").visible(),
            "the button that sends stays on screen"
        );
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
            window.find("proofread-finish-verdict/comment").disabled(),
            Some(true)
        );
        for verdict in ["approve", "request-changes"] {
            let button = window.find(format!("proofread-finish-verdict/{verdict}"));
            assert_eq!(button.disabled(), Some(true), "{verdict}");
            assert!(
                button.label().unwrap().ends_with("(not offered)"),
                "said in words: {:?}",
                button.label()
            );
            assert_eq!(button.description(), Some("Not offered by this provider"));
        }
    })
    .unwrap();
    press(cx, handle, "2");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict")
        );
        assert!(
            label_of(window, "proofread-finish-problem")
                .unwrap()
                .contains("does not take the verdict Approve")
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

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

fn all_labels(window: &gpui_kit::Window) -> Vec<String> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| support::name(&element).map(str::to_owned))
        .collect()
}

fn says(window: &gpui_kit::Window, part: &str) -> bool {
    all_labels(window).iter().any(|label| label.contains(part))
}

fn draft_row(window: &gpui_kit::Window, words: &str) -> String {
    support::finding_rows(window)
        .into_iter()
        .map(|(_, label)| label)
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("a row of the Findings tab about {words}"))
}

fn open_history(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    support::run_command_via(cx, handle, "what was sent");
    settle_until(cx, handle, |window| {
        let (Some(panel), Some(history)) = (
            window.try_find("proofread-finish"),
            window.try_find("proofread-finish-history-heading"),
        ) else {
            return false;
        };
        let (panel, history) = (panel.bounds(), history.bounds());
        history.top() >= panel.top() && history.bottom() <= panel.bottom()
    });
}

fn close_history(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    close_dialog(cx, handle);
}

#[gpui_kit::test]
fn the_panel_leaves_out_an_empty_history_and_keeps_a_sent_one_closed_until_asked(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        handle,
        github: _github,
        environment: _environment,
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .try_find("proofread-finish-history-heading")
                .is_none(),
            "nothing was sent, so there is nothing to list"
        );
    })
    .unwrap();
    choose(cx, handle, "approve");
    preview(cx, handle);
    confirm(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            says(window, "Sent to GitHub"),
            "the receipt shows what was sent"
        );
    })
    .unwrap();
    close_dialog(cx, handle);

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-history-heading").as_deref(),
            Some("Publication history \u{b7} 1")
        );
        assert!(!says(window, "Sent to GitHub"), "closed: only its count");
    })
    .unwrap();
    click(cx, handle, "proofread-finish-history-toggle");
    cx.update_window(handle, |_, window, _| {
        assert!(says(window, "Sent to GitHub"));
    })
    .unwrap();
    click(cx, handle, "proofread-finish-history-toggle");
    cx.update_window(handle, |_, window, _| {
        assert!(!says(window, "Sent to GitHub"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_verdict_stays_on_screen_with_more_findings_than_fit(cx: &mut TestAppContext) {
    let Reviewer {
        handle,
        github: _github,
        environment: _environment,
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    press(cx, handle, "c");
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
        "a long line of review words, ".repeat(60),
    ));
    press(cx, handle, "secondary-v");
    press(cx, handle, "secondary-enter");
    for (width, height) in [(1260., 675.), (640., 480.)] {
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
        );
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let body = window.find("proofread-finish-body").bounds();
            let panel = window.find("proofread-finish").bounds();
            let tops = ["comment", "approve", "request-changes"].map(|verdict| {
                let option = window
                    .find(format!("proofread-finish-verdict/{verdict}"))
                    .bounds();
                assert!(
                    option.top() >= body.bottom() && option.bottom() <= panel.bottom(),
                    "{verdict} is on screen below the scrolling body at \
                     {width}x{height}: {option:?}, {body:?}, {panel:?}"
                );
                option.top()
            });
            assert!(
                tops[0] < tops[1] && tops[1] < tops[2],
                "the three verdicts are rows in order: {tops:?}"
            );
            assert!(
                body.size.height >= window.viewport_size().height / 4.,
                "the body keeps room to read at {width}x{height}: {body:?}"
            );
        })
        .unwrap();
        close_dialog(cx, handle);
    }
}

#[gpui_kit::test]
fn the_verdicts_meanings_align_and_show_or_hide_together(cx: &mut TestAppContext) {
    let Reviewer {
        handle,
        github: _github,
        environment: _environment,
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    for (width, shown) in [(1260., true), (900., false)] {
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(675.)),
        );
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let lefts = ["comment", "approve", "request-changes"].map(|verdict| {
                let row = window
                    .find(format!("proofread-finish-verdict/{verdict}"))
                    .bounds();
                let meaning = window
                    .find(format!("proofread-finish-verdict-meaning/{verdict}"))
                    .bounds();
                assert_eq!(
                    (meaning.center().y - row.center().y).abs() < meaning.size.height / 2.,
                    shown,
                    "{verdict} at {width}: {meaning:?} in {row:?}"
                );
                meaning.left()
            });
            assert!(
                lefts[0] == lefts[1] && lefts[1] == lefts[2],
                "one column at {width}: {lefts:?}"
            );
        })
        .unwrap();
        close_dialog(cx, handle);
    }
}

#[gpui_kit::test]
fn a_history_with_no_attempts_says_nothing_was_sent_yet(cx: &mut TestAppContext) {
    let Reviewer {
        handle,
        github: _github,
        environment: _environment,
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    open_history(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-history-heading").as_deref(),
            Some("Publication history \u{b7} 0")
        );
        assert_eq!(
            label_of(window, "proofread-finish-history-empty").as_deref(),
            Some(
                "Nothing sent yet. What was sent, exactly as it was sent. Editing or \
                 removing a finding never changes it, and nothing here changes GitHub."
            )
        );
        assert!(
            window.try_find("proofread-finish-history-note").is_none(),
            "the explanation is the tooltip's, not a second line"
        );
        assert!(
            window
                .try_find("proofread-finish-history-problem")
                .is_none(),
            "the empty history is not a problem"
        );
    })
    .unwrap();
}

fn first_of_two_sent(cx: &mut TestAppContext, github: GitHub) -> Reviewer {
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    press(cx, handle, "[");
    write_line(cx, handle, SECOND);
    show_draft(cx, handle);
    leave_out(cx, handle, "finding-2");
    prepare(cx, handle, "approve", None);
    preview(cx, handle);
    confirm(cx, handle);
    close_dialog(cx, handle);
    reviewer
}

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

    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("On GitHub since "), "{row}");
        assert_eq!(
            label_of(window, "proofread-findings-summary").as_deref(),
            Some("1 not sent · 1 on GitHub")
        );
    })
    .unwrap();
    assert!(
        is_held_back(cx, handle, "finding-1"),
        "a sent finding is not selected again"
    );
    support::show_files(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window
                .find_all_by_label("1 sent")
                .iter()
                .any(|note| note.visible()),
            "the file's row says `1 sent` in words"
        );
    })
    .unwrap();
    let on_disk = records(&environment);
    assert_eq!(on_disk.len(), 1);
    assert_eq!(on_disk[0]["state"], "confirmed");
    assert_eq!(on_disk[0]["head"], HEAD_SHA);
    assert_eq!(on_disk[0]["verdict"], "approve");
    assert_eq!(on_disk[0]["findings"][0]["text"], FIRST);
    assert_eq!(on_disk[0]["findings"][0]["place"]["line"], 2);

    let (mut app, handle) = restart(cx, &environment);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let first = draft_row(window, FIRST);
        let second = draft_row(window, SECOND);
        assert!(first.contains("On GitHub since "), "{first}");
        assert!(
            first.contains("#pullrequestreview-7000"),
            "the link: {first}"
        );
        assert!(second.contains("Not sent"), "{second}");
    })
    .unwrap();
    assert!(is_held_back(&mut app, handle, "finding-1"));

    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(window, "Sent to GitHub · confirmed by GitHub · 20"));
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

    begin_submission(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
        assert!(
            label_of(window, "proofread-finish-already").is_some() && row.contains("sent 20"),
            "{row}"
        );
        assert!(
            window.try_find("proofread-finish-tick/finding-1").is_none(),
            "the finding GitHub has is not carried again: it has no tick"
        );
    })
    .unwrap();
    close_dialog(&mut app, handle);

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
    click(&mut app, handle, "proofread-finding-edit/finding-1");
    app.update_window(handle, |_, window, cx| window.press("secondary-a", cx))
        .unwrap();
    type_text(&mut app, handle, "FIRST, reworded after sending.");
    press(&mut app, handle, "secondary-enter");
    settle_until(&mut app, handle, |window| {
        window.try_find("proofread-composer").is_none()
    });
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, "reworded after sending");
        assert!(row.contains("Edited since it was sent"), "{row}");
    })
    .unwrap();
    assert!(
        is_held_back(&mut app, handle, "finding-1"),
        "editing does not select it"
    );
    press(&mut app, handle, "escape");
    press(&mut app, handle, "[");
    settle_until(&mut app, handle, |window| {
        window.try_find("proofread-finding/finding-1").is_some()
    });
    app.update_window(handle, |_, window, _| {
        let card = label_of(window, "proofread-finding/finding-1").unwrap();
        assert!(card.contains("reworded after sending"), "{card}");
        let notes = card_text(window, "finding-1");
        assert!(notes.contains("Edited since it was sent"), "{notes}");
        assert!(
            notes.contains(&format!("still says: {FIRST}")),
            "the copy as sent: {notes}"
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

    support::remove_from_card(&mut app, handle, "finding-1");
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
        assert!(says(window, "Sent to GitHub"));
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
        assert!(row.contains("On GitHub since "), "{row}");
    })
    .unwrap();
    prepare(&mut app, handle, "comment", Some("Again, on purpose."));
    app.update_window(handle, |_, window, _| {
        let listed = label_of(window, "proofread-finish-finding/finding-1").unwrap();
        assert!(listed.contains("second copy"), "{listed}");
        assert_eq!(
            window.find("proofread-finish-tick/finding-1").checked(),
            Some(true),
            "put back on purpose, so it is ticked"
        );
    })
    .unwrap();
    preview(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let warning = label_of(window, "proofread-finish-finding/finding-1").unwrap();
        assert!(
            warning.contains("Already sent to GitHub on") && warning.contains("second copy"),
            "the prepared request still says it: {warning}"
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
        assert!(row.contains("Sent 2 times"), "listed each time: {row}");
    })
    .unwrap();
    assert!(
        is_held_back(&mut app, handle, "finding-1"),
        "putting it in was for that submission only"
    );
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
        assert!(says(window, "Sent to GitHub"));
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
            "Not submitted · GitHub did not accept it, nothing was published"
        ));
        assert!(
            says(window, "GitHub said:") && says(window, "Can not approve your own pull request")
        );
        assert!(!says(window, "Sent to GitHub"));
    })
    .unwrap();
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Not sent"), "{row}");
    })
    .unwrap();
    assert_eq!(
        is_ticked(&mut app, handle, "finding-1"),
        Some(true),
        "the selection is kept"
    );
}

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
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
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
            "Not confirmed · it is not known whether GitHub received it"
        ));
        assert!(!says(window, "Sent to GitHub"));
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
        assert!(row.contains("Not confirmed"), "{row}");
        assert!(!row.contains("On GitHub since"), "{row}");
        assert_eq!(
            label_of(window, "proofread-findings-summary").as_deref(),
            Some("1 not confirmed")
        );
        assert_eq!(
            label_of(window, "proofread-finding-stands/finding-1").as_deref(),
            Some("Not confirmed"),
            "{}",
            card_text(window, "finding-1")
        );
        assert!(
            card_text(window, "finding-1").contains("may be on GitHub"),
            "{}",
            card_text(window, "finding-1")
        );
    })
    .unwrap();
    prepare(&mut app, handle, "comment", Some("Trying again."));
    app.update_window(handle, |_, window, _| {
        let uncertain = label_of(window, "proofread-finish-uncertain").unwrap();
        assert!(uncertain.contains("may have reached GitHub"), "{uncertain}");
        assert!(uncertain.contains("Check the pull request"), "{uncertain}");
    })
    .unwrap();
    preview(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let warning = label_of(window, "proofread-finish-finding/finding-1").unwrap();
        assert!(warning.contains("may have reached GitHub"), "{warning}");
        assert!(
            window.try_find("proofread-finish-history-note").is_none()
                && says(window, "It is on GitHub")
                && says(window, "It is not on GitHub"),
            "the question is asked even while the history is closed"
        );
    })
    .unwrap();
    assert_eq!(github.review_posts().len(), 1, "never resent by itself");
    press(&mut app, handle, "escape");

    open_history(&mut app, handle);
    let id = records(&environment)[0]["id"].as_str().unwrap().to_owned();
    click(
        &mut app,
        handle,
        &format!("proofread-finish-history-on-github/{id}"),
    );
    app.update_window(handle, |_, window, _| {
        assert!(says(
            window,
            "Sent to GitHub · recorded by you, not confirmed by GitHub"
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
        assert!(row.contains("On GitHub since "), "{row}");
    })
    .unwrap();
    assert!(
        is_held_back(&mut app, handle, "finding-1"),
        "out of the selection"
    );
}

#[gpui_kit::test]
fn a_not_confirmed_review_is_read_and_settled_as_not_on_github_from_the_keyboard_alone(
    cx: &mut TestAppContext,
) {
    let (_github, environment, mut app, handle) = dropped_and_restarted(cx);
    let id = records(&environment)[0]["id"].as_str().unwrap().to_owned();
    open_history(&mut app, handle);
    app.update_window(handle, |_, window, cx| {
        assert!(says(window, "Not confirmed · it is not known whether"));
        assert!(says(window, "Verdict: Comment"));
        assert!(says(
            window,
            &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
        ));
        tab_to(
            window,
            cx,
            &format!("proofread-finish-history-not-on-github/{id}"),
        );
        window.press("space", cx);
        window.render_frame(cx);
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(says(
            window,
            "Not submitted · you checked: it is not on GitHub"
        ));
        assert!(!says(window, "Not confirmed · it is not known whether"));
    })
    .unwrap();
    assert_eq!(records(&environment)[0]["state"], "not-submitted");
    assert_eq!(records(&environment)[0]["settled_by"], "reviewer");
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(row.contains("Not sent"), "{row}");
    })
    .unwrap();
    assert_eq!(is_ticked(&mut app, handle, "finding-1"), Some(true));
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
        press(cx, handle, "secondary-shift-enter");
        let seen = watcher.join().expect("the watcher");
        (seen, ())
    });
    let () = pending;
    assert_eq!(seen, 1);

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
            "Not confirmed · it is not known whether GitHub received it"
        ));
        assert!(says(window, "closed before the answer arrived"));
        assert!(!says(window, "Sent to GitHub"));
    })
    .unwrap();
    assert_eq!(records(&after)[0]["state"], "not-confirmed");
    close_history(&mut app, handle);
    show_draft(&mut app, handle);
    app.update_window(handle, |_, window, _| {
        let row = draft_row(window, FIRST);
        assert!(
            row.contains("Not confirmed") && !row.contains("On GitHub since"),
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
        assert!(row.contains("On GitHub since "), "{row}");
    })
    .unwrap();
    open_history(cx, handle);
    let id = records(&environment)[0]["id"].as_str().unwrap().to_owned();
    cx.update_window(handle, |_, window, _| {
        let revision =
            label_of(window, &format!("proofread-finish-history-revision/{id}")).unwrap();
        assert!(
            revision.contains(&format!("head {HEAD_SHA} ")),
            "{revision}"
        );
        assert!(!revision.contains(NEWER_HEAD_SHA), "{revision}");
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
    show_draft(&mut app, handle);
    put_back(&mut app, handle, "finding-2");
    prepare(&mut app, handle, "comment", Some("Trying anyway."));
    app.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    app.run_until_parked();
    app.update_window(handle, |_, window, _| {
        let problem = label_of(window, "proofread-finish-history-problem").unwrap();
        assert!(
            problem.contains("cannot be read") && problem.contains("writes nothing over it"),
            "{problem}"
        );
        assert!(
            window.try_find("proofread-finish-history-empty").is_none(),
            "not shown as empty"
        );
        let blocked = label_of(window, "proofread-finish-blocked").unwrap();
        assert!(
            blocked.contains("cannot be read") && blocked.contains("writes nothing over it"),
            "{blocked}"
        );
        assert_eq!(
            window.find("proofread-finish-send").disabled(),
            Some(true),
            "sending is unavailable"
        );
    })
    .unwrap();
    press(&mut app, handle, "secondary-shift-enter");
    app.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "{ this is not a history",
        "nothing is written over it"
    );
    assert_eq!(github.review_posts().len(), 1, "nothing was sent");
}

#[gpui_kit::test]
fn the_panel_with_its_history_fits_the_window_at_the_common_and_the_smallest_sizes(
    cx: &mut TestAppContext,
) {
    let reviewer = first_of_two_sent(cx, GitHub::serving([pull_request()]));
    let handle = reviewer.handle();
    for (width, height) in [(1366., 768.), (640., 480.)] {
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
        );
        open_history(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let viewport = window.viewport_size();
            let panel = window.find("proofread-finish").bounds();
            assert!(
                panel.right() <= viewport.width && panel.bottom() <= viewport.height,
                "the panel fits the window: {panel:?} in {viewport:?}"
            );
            assert!(window.find("proofread-finish-send").visible());
            if width > 1000. {
                assert!(window.find("diff-body").bounds().size.height >= viewport.height / 2.);
            }
        })
        .unwrap();
        close_history(cx, handle);
    }
}

#[gpui_kit::test]
fn the_panel_beside_the_shown_sidebar_stays_inside_the_window_and_wraps_its_text(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let long = "a long line of review words, ".repeat(16);
    write_line(cx, handle, &long);
    press(cx, handle, "secondary-b");
    settle_until(cx, handle, |window| {
        window.find("proofread-sidebar-toggle").label() == Some("Hide the repository sidebar")
    });
    for (width, height) in [(1260., 675.), (1366., 768.), (640., 480.)] {
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
        );
        cx.run_until_parked();
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let viewport = window.viewport_size();
            let panel = window.find("proofread-finish").bounds();
            assert!(
                panel.left() >= gpui_kit::px(0.)
                    && panel.right() <= viewport.width
                    && panel.bottom() <= viewport.height,
                "the panel is inside the {width}x{height} window: {panel:?} in {viewport:?}"
            );
            if width > 1000. {
                let diff = window.find("diff-body").bounds();
                assert!(
                    diff.right() <= panel.left() + gpui_kit::px(1.),
                    "beside the diff at {width}x{height}, not over it: {diff:?} and {panel:?}"
                );
            }
            for id in [
                "proofread-finish-close",
                "proofread-finish-lines",
                "proofread-finish-verdict/comment",
                "proofread-finish-verdict/approve",
                "proofread-finish-verdict/request-changes",
            ] {
                let bounds = window.find(id).bounds();
                assert!(
                    bounds.left() >= panel.left() && bounds.right() <= panel.right(),
                    "{id} is inside the panel at {width}x{height}: {bounds:?} in {panel:?}"
                );
            }
            let send = window.find("proofread-finish-send").bounds();
            assert!(
                send.left() >= gpui_kit::px(0.) && send.right() <= window.viewport_size().width,
                "the send button is on screen at {width}x{height}: {send:?}"
            );
            let id = "proofread-finish-close";
            let bounds = window.find(id).bounds();
            assert!(
                bounds.top() >= panel.top() && bounds.bottom() <= panel.bottom(),
                "{id} is on screen at {width}x{height}: {bounds:?} in {panel:?}"
            );
        })
        .unwrap();
        close_dialog(cx, handle);
    }
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn the_panel_holds_a_long_markdown_finding_inside_a_1000_wide_window(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let long = format!(
        "{}[a link with a long label](https://example.com/a/very/long/path/that/goes/on)\n\n- **bold outer item** with `inline code`\n  - nested item with more words than fit on one line, {}\n",
        "**bold words that keep going** ".repeat(12),
        "again and again ".repeat(8)
    );
    write_line(cx, handle, &long);
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(700.)),
    );
    cx.run_until_parked();
    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let viewport = window.viewport_size();
        let panel = window.find("proofread-finish").bounds();
        assert!(
            panel.left() >= gpui_kit::px(0.)
                && panel.right() <= viewport.width
                && panel.bottom() <= viewport.height,
            "the panel is inside the window: {panel:?} in {viewport:?}"
        );
        for id in ["proofread-finish-lines", "proofread-finish-send"] {
            let bounds = window.find(id).bounds();
            assert!(
                bounds.left() >= panel.left() && bounds.right() <= panel.right(),
                "{id} is inside the panel: {bounds:?} in {panel:?}"
            );
        }
        for input in window.find_all_by_role(Role::MultilineTextInput) {
            let bounds = input.bounds();
            assert!(
                bounds.right() <= panel.right(),
                "a text field is inside the panel: {bounds:?} in {panel:?}"
            );
        }
    })
    .unwrap();
}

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

fn handoff_preview(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Handoff preview"))
        .and_then(|input| input.value().map(str::to_owned))
        .unwrap_or_default()
}

fn reading_position(window: &gpui_kit::Window) -> (Option<String>, Option<String>) {
    (
        label_of(window, "proofread-file-indicator"),
        support::change_indicator(window),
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

    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    press(cx, handle, "r");
    press(cx, handle, "[");
    press(cx, handle, "n");
    write_line(cx, handle, SECOND);
    let (coverage, position) = cx
        .update_window(handle, |_, window, _| {
            (
                label_of(window, "proofread-files-coverage").expect("coverage is shown"),
                reading_position(window),
            )
        })
        .unwrap();
    assert!(coverage.contains("1 by you"), "{coverage}");
    assert_eq!(position.0.as_deref(), Some("File 1 of 2"), "{position:?}");
    let second_change = position.1.clone().expect("a change position");
    assert!(second_change.contains('2'), "{second_change}");

    leave_out(cx, handle, "finding-2");
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-finish-handoff-tick/finding-1")
            .is_some()
    });
    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    support::choose_finish_destination(cx, handle, 0);
    prepare(cx, handle, "comment", Some("One question."));
    preview(cx, handle);
    confirm(cx, handle);
    close_dialog(cx, handle);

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

    support::run_command_via(cx, handle, "Agent handoff…");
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
    click(cx, handle, "proofread-finish-handoff-copy");
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    let writes_before_restart = github.writes().len();

    let mut app = cx.new_app();
    let (reopened, view) = open(&mut app, &environment);
    connect_account(&mut app, &view);
    settle_until(&mut app, reopened, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-write-finding").is_some()
    });

    app.update_window(reopened, |_, window, _| {
        assert_eq!(
            reading_position(window),
            position,
            "the same file and change"
        );
        assert_eq!(
            label_of(window, "proofread-files-coverage").as_deref(),
            Some(coverage.as_str())
        );
    })
    .unwrap();

    show_draft(&mut app, reopened);
    app.update_window(reopened, |_, window, _| {
        let first = draft_row(window, FIRST);
        let second = draft_row(window, SECOND);
        assert!(first.contains("On GitHub since "), "{first}");
        assert!(second.contains("Not sent"), "{second}");
    })
    .unwrap();
    assert!(
        is_held_back(&mut app, reopened, "finding-1"),
        "the sent finding is no longer selected for the forge"
    );
    let on_disk = draft_text(&environment);
    for words in [FIRST, SECOND] {
        assert!(on_disk.contains(words), "{words} is kept word for word");
    }

    open_history(&mut app, reopened);
    app.update_window(reopened, |_, window, _| {
        assert!(says(window, "Sent to GitHub · confirmed by GitHub · 20"));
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

    assert_eq!(
        github.writes().len(),
        writes_before_restart,
        "no request was made by the restart"
    );
    assert_eq!(github.review_posts().len(), 1);
}

fn three_line_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.files[1].new = Some("# Reader notes\nsecond line\nthird line\n");
    pull
}

#[gpui_kit::test]
fn a_line_selected_in_one_file_is_not_carried_to_another(cx: &mut TestAppContext) {
    let reviewer = reviewer(cx, GitHub::serving([three_line_pull_request()]), None);
    let handle = reviewer.handle();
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

    press(cx, handle, "]");
    press(cx, handle, "c");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_some(),
            "a composer opened"
        );
        assert_eq!(
            label_of(window, "proofread-composer-scope-line").as_deref(),
            Some("Line 2"),
            "on the first changed line of the file now on screen"
        );
        assert_eq!(
            label_of(window, "proofread-selected-line").as_deref(),
            Some("Selected: line 2 of src/lib.rs (modified side)"),
            "not about the file that was left"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_selected_line_says_which_lines_are_selected_now(cx: &mut TestAppContext) {
    let reviewer = reviewer(cx, GitHub::serving([three_line_pull_request()]), None);
    let handle = reviewer.handle();
    press(cx, handle, "enter");
    press(cx, handle, "down");
    press(cx, handle, "shift-down");
    cx.update_window(handle, |_, window, _| {
        let selected = label_of(window, "proofread-selected-line").expect("the selection");
        assert_eq!(
            selected,
            "Selected: from line 1 (modified side) to line 2 (modified side) of docs/notes.md",
            "the marker follows the selection"
        );
    })
    .unwrap();
    press(cx, handle, "shift-up");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-selected-line").as_deref(),
            Some("Selected: line 1 of docs/notes.md (modified side)")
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
    // The library is the second file: the notes sort before it in the tree.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    github.advance(rewritten_pull_request());
    update_review(cx, handle);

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

    begin_submission(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let narrowed = label_of(window, "proofread-finish-narrowed")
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
            window.try_find("proofread-finish-narrowed").is_none(),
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
        let outcome = label_of(window, "proofread-finish-outcome").unwrap();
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
fn closing_the_window_with_a_finding_still_being_typed_keeps_the_words_and_does_not_ask(
    cx: &mut TestAppContext,
) {
    let Reviewer {
        github: _github,
        handle,
        environment,
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    press(cx, handle, "c");
    type_text(cx, handle, "Half a thought");
    let mut visual = VisualTestContext::from_window(handle, cx);
    assert!(
        visual.simulate_close(),
        "the window closes at once: words that are kept need no question"
    );
    drop(visual);

    let (mut app, restarted) = restart(cx, &environment);
    app.update_window(restarted, |_, window, _| {
        let waiting = [Role::Label, Role::Status]
            .into_iter()
            .flat_map(|role| window.find_all_by_role(role))
            .filter_map(|element| support::name(&element).map(str::to_owned))
            .any(|label| label.contains("A draft finding is waiting"));
        assert!(waiting, "the place says that a draft is waiting");
    })
    .unwrap();
    press(&mut app, restarted, "c");
    app.update_window(restarted, |_, window, _| {
        let input = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Finding text"))
            .expect("the composer offers the words again");
        assert_eq!(input.value(), Some("Half a thought"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn quitting_with_a_finding_still_being_typed_does_not_wait_for_it(cx: &mut TestAppContext) {
    let Reviewer {
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, GitHub::serving([pull_request()]), None);
    press(cx, handle, "c");
    type_text(cx, handle, "Half a thought");
    cx.update_window(handle, |_, window, cx| window.press("secondary-q", cx))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !cx.windows().is_empty() && std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let _ = cx.update_window(handle, |_, window, cx| window.render_frame(cx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(cx.windows().is_empty(), "the quit went ahead");
}

#[gpui_kit::test]
fn a_sent_finding_says_on_github_since_a_date_and_carries_the_link(cx: &mut TestAppContext) {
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
            card.starts_with("Your finding on line 2 of src/lib.rs"),
            "{card}"
        );
        let stands = label_of(window, "proofread-finding-stands/finding-1").unwrap();
        assert!(stands.starts_with("On GitHub since "), "{stands}");
        assert!(
            stands.contains("http"),
            "the card carries the link to the review: {stands}"
        );
        assert!(
            window
                .try_find("proofread-finding-link/finding-1")
                .is_some(),
            "and a control that opens it"
        );
        assert!(
            !card.contains("rivate") && !stands.contains("this device"),
            "no privacy wording: {card} {stands}"
        );
    })
    .unwrap();
}

mod panel {
    use super::*;

    fn long_pull_request() -> PullRequest {
        let mut pull = pull_request();
        let lines: String = (0..160).map(|n| format!("fn line_{n}() {{}}\n")).collect();
        // The long file is the notes, which the file tree lists first.
        pull.files[1].new = Some(Box::leak(lines.into_boxed_str()));
        pull
    }

    fn position(window: &gpui_kit::Window) -> String {
        label_of(window, "proofread-file-indicator").unwrap_or_default()
    }

    #[gpui_kit::test]
    fn the_summary_continues_a_list_and_keeps_its_other_keys(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let reviewer = reviewer(cx, github, None);
        let handle = reviewer.handle();
        begin_submission(cx, handle);

        write_summary(cx, handle, "- a");
        press(cx, handle, "enter");
        type_text(cx, handle, "b");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "- a\n- b");
        })
        .unwrap();

        press(cx, handle, "secondary-k");
        cx.update_window(handle, |_, window, _| {
            assert!(window.find("proofread-picker").visible(), "the palette");
        })
        .unwrap();
        press(cx, handle, "escape");

        // Off a list, Tab still leaves the field for the next control.
        cx.update_window(handle, |_, window, cx| {
            window.input("\nplain", cx);
        })
        .unwrap();
        press(cx, handle, "tab");
        cx.update_window(handle, |_, window, _| {
            let focused = window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .any(|input| input.focused() == Some(true));
            assert!(!focused, "Tab moved the keyboard off the summary");
            assert_eq!(summary_of(window), "- a\n- b\nplain", "and wrote no tab");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn tab_on_a_list_line_in_the_summary_indents_it_and_shift_tab_outdents_it(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()]);
        let reviewer = reviewer(cx, github, None);
        let handle = reviewer.handle();
        begin_submission(cx, handle);

        write_summary(cx, handle, "- a");
        press(cx, handle, "tab");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "  - a");
        })
        .unwrap();
        press(cx, handle, "shift-tab");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "- a");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_single_keys_type_in_the_summary_and_choose_a_verdict_only_while_the_panel_is_open(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()]);
        let reviewer = reviewer(cx, github, None);
        let handle = reviewer.handle();

        press(cx, handle, "2");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-finish").is_none());
        })
        .unwrap();
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-finish-verdict-label").as_deref(),
                Some("Verdict"),
                "the key pressed before the panel opened chose nothing"
            );
        })
        .unwrap();

        write_summary(cx, handle, "s123");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "s123");
            assert_eq!(
                label_of(window, "proofread-finish-verdict-label").as_deref(),
                Some("Verdict")
            );
        })
        .unwrap();

        press(cx, handle, "tab");
        for (key, verdict) in [("3", "Request changes"), ("1", "Comment"), ("2", "Approve")] {
            cx.update_window(handle, |_, window, cx| {
                tab_to(window, cx, "proofread-finish-verdict/comment");
                window.press(key, cx);
                window.render_frame(cx);
            })
            .unwrap();
            cx.update_window(handle, |_, window, _| {
                assert_eq!(
                    label_of(window, "proofread-finish-verdict-label"),
                    Some(format!("Verdict: {verdict}"))
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn the_request_is_prepared_again_when_the_verdict_or_a_tick_changes_and_after_a_pause_in_typing(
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
        prepare(cx, handle, "comment", Some("Before."));
        cx.update_window(handle, |_, window, _| {
            assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
            let why = label_of(window, "proofread-finish-blocked").unwrap();
            assert!(why.contains("out of date"), "{why}");
            assert!(window.try_find("proofread-finish-ready").is_none());
        })
        .unwrap();
        press(cx, handle, "secondary-shift-enter");
        assert!(
            github.writes().is_empty(),
            "nothing goes while it is out of date"
        );

        preview(cx, handle);
        toggle_raw_request(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let raw = label_of(window, "proofread-finish-raw").unwrap();
            assert!(raw.contains("Before."), "{raw}");
            assert!(raw.contains(FIRST), "{raw}");
        })
        .unwrap();

        click(cx, handle, "proofread-finish-tick/finding-1");
        preview(cx, handle);
        toggle_raw_request(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let raw = label_of(window, "proofread-finish-raw").unwrap();
            assert!(!raw.contains(FIRST), "left out of the request: {raw}");
            assert_eq!(
                window.find("proofread-finish-send").label(),
                Some("Comment")
            );
        })
        .unwrap();

        choose(cx, handle, "request-changes");
        preview(cx, handle);
        toggle_raw_request(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let raw = label_of(window, "proofread-finish-raw").unwrap();
            assert!(raw.contains("REQUEST_CHANGES"), "{raw}");
        })
        .unwrap();
        assert!(github.writes().is_empty());
    }

    #[gpui_kit::test]
    fn a_request_that_could_not_be_prepared_is_said_and_nothing_can_be_sent(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()]);
        let Reviewer {
            github,
            handle,
            environment: _environment,
            ..
        } = reviewer(cx, github, None);
        github.stop();
        prepare(cx, handle, "approve", None);
        preview(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let outcome = label_of(window, "proofread-finish-outcome").unwrap();
            assert!(
                outcome.contains("could not be prepared") && outcome.contains("nothing was sent"),
                "{outcome}"
            );
            assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
            assert!(window.try_find("proofread-finish-prepare").is_some());
            let approve = window.find("proofread-finish-verdict/approve");
            assert_eq!(approve.label(), Some("Approve"));
            assert_eq!(approve.checked(), Some(true), "the verdict is kept");
        })
        .unwrap();
        assert!(github.writes().is_empty());
    }

    #[gpui_kit::test]
    fn the_diff_stays_scrollable_and_a_file_can_be_chosen_with_the_panel_open(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([long_pull_request()]);
        let reviewer = reviewer(cx, github, None);
        let handle = reviewer.handle();
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                position(window).starts_with("File 1 of 2"),
                "{}",
                position(window)
            );
            let diff = window.find("diff-body").bounds();
            let panel = window.find("proofread-finish").bounds();
            assert!(
                diff.right() <= panel.left() + gpui_kit::px(1.),
                "the diff is beside the panel, not under it"
            );
            window.render_frame(cx);
        })
        .unwrap();
        let mut reached = false;
        for _ in 0..60 {
            cx.update_window(handle, |_, window, cx| {
                window.scroll(
                    "diff-body",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(-800.),
                    )),
                    cx,
                );
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
            reached = cx
                .update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    position(window).starts_with("File 2 of 2")
                })
                .unwrap();
            if reached {
                break;
            }
        }
        assert!(reached, "the wheel scrolled the diff beside the panel");

        cx.update_window(handle, |_, window, cx| {
            window.press("secondary-g", cx);
            window.render_frame(cx);
            window.input("notes.md", cx);
            window.render_frame(cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        settle_until(cx, handle, |window| {
            position(window).starts_with("File 1 of 2")
        });
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-finish").is_some(), "still open");
        })
        .unwrap();
    }
    #[gpui_kit::test]
    fn c_shift_c_and_e_work_from_the_diff_while_the_panel_has_the_keyboard(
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
        prepare(cx, handle, "approve", None);
        preview(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, "proofread-finish-verdict/approve");
            assert!(window.try_find("proofread-finish").is_some());
        })
        .unwrap();

        write_summary(cx, handle, "cCe");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(summary_of(window), "cCe");
            assert!(window.try_find("proofread-composer").is_none());
        })
        .unwrap();
        press(cx, handle, "tab");
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, "proofread-finish-verdict/approve");
        })
        .unwrap();

        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_some(), "c");
            assert!(window.try_find("proofread-finish").is_some());
        })
        .unwrap();
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, cx| {
            if window.try_find("proofread-composer").is_some() {
                panic!("escape closes the composer first");
            }
            tab_to(window, cx, "proofread-finish-verdict/approve");
        })
        .unwrap();
        press(cx, handle, "shift-c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window
                    .try_find("proofread-composer-scope-file")
                    .and_then(|segment| segment.checked()),
                Some(true),
                "shift-c writes on the file"
            );
        })
        .unwrap();
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, cx| {
            tab_to(window, cx, "proofread-finish-verdict/approve");
        })
        .unwrap();
        press(cx, handle, "e");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-composer").is_some(),
                "e edits the finding under the selected line"
            );
        })
        .unwrap();
        assert!(github.writes().is_empty());
    }
}

mod history {
    use super::*;

    fn reopened(
        cx: &mut TestAppContext,
        environment: &Environment,
    ) -> (TestAppContext, AnyWindowHandle) {
        let (mut app, handle) = restart(cx, environment);
        begin_submission(&mut app, handle);
        (app, handle)
    }

    fn send_summary(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
        begin_submission(cx, handle);
        choose(cx, handle, "comment");
        write_summary(cx, handle, words);
        preview(cx, handle);
        confirm(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-finish-accepted").is_some(),
                "sent: {:?}",
                label_of(window, "proofread-finish-outcome")
            );
        })
        .unwrap();
        close_dialog(cx, handle);
    }

    fn heading(window: &gpui_kit::Window, id: &str) -> Option<String> {
        label_of(window, id)
    }

    #[gpui_kit::test]
    fn a_finding_already_on_github_is_listed_apart_and_sent_again_only_on_purpose(
        cx: &mut TestAppContext,
    ) {
        let Reviewer {
            github,
            environment,
            ..
        } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
        let (mut app, handle) = reopened(cx, &environment);
        app.update_window(handle, |_, window, _| {
            assert_eq!(
                heading(window, "proofread-finish-already").as_deref(),
                Some("Already on GitHub · 1")
            );
            let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
            assert!(
                row.contains(FIRST) && row.contains("sent 20") && row.contains("with Approve"),
                "the group says when it was sent: {row}"
            );
            assert!(
                window.try_find("proofread-finish-tick/finding-1").is_none(),
                "it is not ticked, and has no tick to press by accident"
            );
            let again = window.find("proofread-finish-again/finding-1");
            assert_eq!(
                again.label().map(|label| label.contains("second copy")),
                Some(true)
            );
        })
        .unwrap();
        choose(&mut app, handle, "comment");
        write_summary(&mut app, handle, "Again.");
        preview(&mut app, handle);
        app.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-finish-send").label(),
                Some("Comment"),
                "no finding is in the request"
            );
        })
        .unwrap();

        click(&mut app, handle, "proofread-finish-again/finding-1");
        preview(&mut app, handle);
        app.update_window(handle, |_, window, _| {
            let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
            assert!(
                row.contains("Already sent to GitHub on") && row.contains("second copy"),
                "the finding says it was already sent, in its group: {row}"
            );
            assert_eq!(
                window.find("proofread-finish-tick/finding-1").checked(),
                Some(true)
            );
            assert!(
                window
                    .try_find("proofread-finish-again/finding-1")
                    .is_none()
            );
            assert_eq!(
                heading(window, "proofread-finish-already").as_deref(),
                Some("Already on GitHub · 1"),
                "still in its group"
            );
            assert_eq!(
                heading(window, "proofread-finish-lines").as_deref(),
                Some("Comments on lines · 0 of 1"),
                "not moved among the comments on lines: only the finding left out is there"
            );
            assert_eq!(
                window.find("proofread-finish-send").label(),
                Some("Comment · 1 finding"),
                "the prepared request carries it"
            );
        })
        .unwrap();
        assert_eq!(github.review_posts().len(), 1, "nothing before sending");
        confirm(&mut app, handle);
        let bodies = posted(&github);
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[1]["comments"][0]["body"], FIRST);
        assert_eq!(records(&environment).len(), 2);

        close_dialog(&mut app, handle);
        begin_submission(&mut app, handle);
        app.update_window(handle, |_, window, _| {
            assert!(
                window
                    .try_find("proofread-finish-again/finding-1")
                    .is_some()
            );
            assert!(window.try_find("proofread-finish-tick/finding-1").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn send_again_lives_for_the_session_and_a_restart_puts_the_finding_back_in_its_group(
        cx: &mut TestAppContext,
    ) {
        let Reviewer {
            environment,
            handle,
            github: _github,
        } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
        begin_submission(cx, handle);
        click(cx, handle, "proofread-finish-again/finding-1");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-finish-tick/finding-1").checked(),
                Some(true)
            );
        })
        .unwrap();
        click(cx, handle, "proofread-finish-tick/finding-1");
        cx.update_window(handle, |_, window, _| {
            assert!(
                window
                    .try_find("proofread-finish-again/finding-1")
                    .is_some()
            );
        })
        .unwrap();
        click(cx, handle, "proofread-finish-again/finding-1");
        let (mut again, handle) = reopened(cx, &environment);
        again
            .update_window(handle, |_, window, _| {
                assert!(
                    window
                        .try_find("proofread-finish-again/finding-1")
                        .is_some(),
                    "a restart asks again before a second copy is sent"
                );
                assert!(window.try_find("proofread-finish-tick/finding-1").is_none());
            })
            .unwrap();
    }

    fn not_confirmed_case(cx: &mut TestAppContext, on_github: bool) {
        let (_github, environment, mut app, handle) = dropped_and_restarted(cx);
        open_history(&mut app, handle);
        let id = records(&environment)[0]["id"].as_str().unwrap().to_owned();
        app.update_window(handle, |_, window, _| {
            assert_eq!(
                heading(window, "proofread-finish-not-confirmed").as_deref(),
                Some("Not confirmed · 1")
            );
            let notice = label_of(window, "proofread-finish-not-confirmed-note").unwrap();
            assert!(
                notice.contains("may have reached GitHub")
                    && notice.contains("Check the pull request first"),
                "{notice}"
            );
            let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
            assert!(row.contains(FIRST), "{row}");
            assert!(
                window.try_find("proofread-finish-tick/finding-1").is_none(),
                "unticked"
            );
            assert!(window.try_find("proofread-finish-lines").is_none());
            assert!(
                says(
                    window,
                    "Not confirmed · it is not known whether GitHub received it"
                ),
                "the history says it in the same panel"
            );
            assert!(says(window, "It is on GitHub") && says(window, "It is not on GitHub"));
        })
        .unwrap();
        let button = if on_github {
            format!("proofread-finish-history-on-github/{id}")
        } else {
            format!("proofread-finish-history-not-on-github/{id}")
        };
        click(&mut app, handle, &button);
        app.update_window(handle, |_, window, _| {
            assert!(
                window.try_find("proofread-finish-not-confirmed").is_none(),
                "settled: no longer listed as not confirmed"
            );
            assert!(!says(window, "Not confirmed · it is not known whether"));
            if on_github {
                assert_eq!(
                    heading(window, "proofread-finish-already").as_deref(),
                    Some("Already on GitHub · 1")
                );
                let row = label_of(window, "proofread-finish-finding/finding-1").unwrap();
                assert!(row.contains("sent 20"), "{row}");
                assert!(
                    window
                        .try_find("proofread-finish-again/finding-1")
                        .is_some()
                );
                assert!(says(
                    window,
                    "Sent to GitHub · recorded by you, not confirmed by GitHub"
                ));
            } else {
                assert_eq!(
                    heading(window, "proofread-finish-lines").as_deref(),
                    Some("Comments on lines · 1"),
                    "back among what is sent"
                );
                assert_eq!(
                    window.find("proofread-finish-tick/finding-1").checked(),
                    Some(true)
                );
                assert!(says(
                    window,
                    "Not submitted · you checked: it is not on GitHub"
                ));
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn settling_a_not_confirmed_attempt_as_on_github_moves_its_finding_to_already_on_github(
        cx: &mut TestAppContext,
    ) {
        not_confirmed_case(cx, true);
    }

    #[gpui_kit::test]
    fn settling_a_not_confirmed_attempt_as_not_on_github_puts_its_finding_back_in_the_review(
        cx: &mut TestAppContext,
    ) {
        not_confirmed_case(cx, false);
    }

    #[gpui_kit::test]
    fn the_history_after_a_restart_lists_every_attempt_newest_first(cx: &mut TestAppContext) {
        let Reviewer {
            environment,
            handle,
            github: _github,
        } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
        send_summary(cx, handle, "The second review.");
        let (mut app, handle) = restart(cx, &environment);
        open_history(&mut app, handle);
        let ids: Vec<String> = records(&environment)
            .iter()
            .map(|record| record["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids.len(), 2);
        app.update_window(handle, |_, window, _| {
            assert_eq!(
                heading(window, "proofread-finish-history-heading").as_deref(),
                Some("Publication history · 2")
            );
            let top = |id: &str| {
                window
                    .find(format!("proofread-finish-history-record/{id}"))
                    .bounds()
                    .origin
                    .y
            };
            assert!(top(&ids[1]) < top(&ids[0]), "the newest attempt is first");
            assert!(says(window, "Summary as sent: The second review."));
            assert!(says(
                window,
                "No summary: the review carried only its verdict and comments."
            ));
            assert!(says(
                window,
                &format!("Comment as sent on src/lib.rs, line 2: {FIRST}")
            ));
            assert!(says(window, "Verdict: Approve") && says(window, "Verdict: Comment"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn the_palette_opens_the_panel_scrolled_to_the_history(cx: &mut TestAppContext) {
        let Reviewer {
            environment,
            handle,
            github: _github,
        } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
        for round in 0..4 {
            send_summary(cx, handle, &format!("Another review, number {round}."));
        }
        assert_eq!(records(&environment).len(), 5);
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(480.)),
        );
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let body = window.find("proofread-finish-body").bounds();
            let history = window.find("proofread-finish-history-heading").bounds();
            assert!(
                history.bottom() > body.bottom(),
                "the form pushes the history below the fold: {history:?} in {body:?}"
            );
        })
        .unwrap();
        close_dialog(cx, handle);

        support::run_command_via(cx, handle, "what was sent");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-finish").is_some()
        });
        settle_until(cx, handle, |window| {
            let body = window.find("proofread-finish-body").bounds();
            let history = window.find("proofread-finish-history-heading").bounds();
            history.top() >= body.top() && history.bottom() <= body.bottom()
        });
        cx.update_window(handle, |_, window, _| {
            assert!(window.find("proofread-finish-history-heading").visible());
        })
        .unwrap();

        cx.update_window(handle, |_, window, cx| {
            window.press("home", cx);
        })
        .unwrap();
        support::run_command_via(cx, handle, "what was sent");
        settle_until(cx, handle, |window| {
            let body = window.find("proofread-finish-body").bounds();
            let history = window.find("proofread-finish-history-heading").bounds();
            history.top() >= body.top() && history.bottom() <= body.bottom()
        });
    }

    #[gpui_kit::test]
    fn the_dialog_and_its_chord_are_gone(cx: &mut TestAppContext) {
        let Reviewer { handle, .. } = first_of_two_sent(cx, GitHub::serving([pull_request()]));
        press(cx, handle, "secondary-alt-h");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-history").is_none());
            assert!(window.try_find("proofread-finish").is_none());
        })
        .unwrap();
    }
}

fn card_text(window: &gpui_kit::Window, id: &str) -> String {
    let mut text = label_of(window, &format!("proofread-finding-stands/{id}")).unwrap_or_default();
    for index in 0..8 {
        if let Some(note) = label_of(window, &format!("proofread-finding-note{index}/{id}")) {
            text.push(' ');
            text.push_str(&note);
        }
    }
    text
}

mod verdict_asked_again {
    use super::*;

    fn verdict_words(window: &gpui_kit::Window) -> String {
        label_of(window, "proofread-finish-verdict-label").unwrap_or_default()
    }

    fn asks_for_a_verdict(window: &gpui_kit::Window) {
        assert_eq!(verdict_words(window), "Verdict");
        for verdict in ["approve", "comment", "request-changes"] {
            assert_ne!(
                window
                    .find(format!("proofread-finish-verdict/{verdict}"))
                    .checked(),
                Some(true),
                "{verdict} is not chosen"
            );
        }
    }

    /// As a build that kept the verdict left the draft on this device.
    fn keep_a_verdict_as_an_older_build_did(environment: &Environment) {
        let drafts = environment.directory.path().join("state/drafts");
        let draft = std::fs::read_dir(&drafts)
            .expect("the drafts")
            .map(|entry| entry.expect("a draft").path())
            .find(|path| {
                let name = path.to_string_lossy();
                name.ends_with(".json") && !name.ends_with(".choices.json")
            })
            .expect("the review's draft");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&draft).expect("the draft"))
                .expect("a document");
        let choices = serde_json::json!({
            "version": 1,
            "source": saved["source"],
            "review": saved["review"],
            "verdict": "approve",
        });
        std::fs::write(draft.with_extension("choices.json"), choices.to_string())
            .expect("the choices");
    }

    #[gpui_kit::test]
    fn the_verdict_is_asked_for_each_time_the_panel_opens(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let Reviewer {
            github,
            handle,
            environment,
            ..
        } = reviewer(cx, github, None);
        write_line(cx, handle, FIRST);
        prepare(cx, handle, "request-changes", Some("Kept words."));
        close_dialog(cx, handle);
        begin_submission(cx, handle);
        cx.update_window(handle, |_, window, _| {
            asks_for_a_verdict(window);
            assert_eq!(summary_of(window), "Kept words.", "the summary is kept");
        })
        .unwrap();
        close_dialog(cx, handle);

        let (mut restarted, handle) = restart(cx, &environment);
        begin_submission(&mut restarted, handle);
        restarted
            .update_window(handle, |_, window, _| asks_for_a_verdict(window))
            .unwrap();
        assert!(github.writes().is_empty());
    }

    #[gpui_kit::test]
    fn a_double_click_on_finish_review_sends_nothing(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let Reviewer {
            github,
            handle,
            environment,
            ..
        } = reviewer(cx, github, None);
        write_line(cx, handle, FIRST);
        cx.run_until_parked();
        keep_a_verdict_as_an_older_build_did(&environment);

        let (mut restarted, handle) = restart(cx, &environment);
        let cx = &mut restarted;
        support::settle_main_button(cx, handle);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let at = window.find("proofread-finish-review").bounds().center();
            for _ in 0..2 {
                window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
                window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
                window.render_frame(cx);
            }
        })
        .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("proofread-finish").is_some());
            asks_for_a_verdict(window);
        })
        .unwrap();
        assert!(github.writes().is_empty(), "{:?}", github.writes());
    }

    #[gpui_kit::test]
    fn a_press_right_after_the_button_became_another_one_is_not_taken(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let Reviewer {
            github,
            handle,
            environment: _environment,
            ..
        } = reviewer(cx, github, None);
        write_line(cx, handle, FIRST);
        prepare(cx, handle, "approve", None);
        preview(cx, handle);
        confirm(cx, handle);
        assert_eq!(github.writes().len(), 1);

        let press_done = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click("proofread-finish-done", cx);
                window.render_frame(cx);
                window.try_find("proofread-finish").is_some()
            })
            .unwrap()
        };
        assert!(
            press_done(cx),
            "the second half of a double-click on Send does not close the receipt"
        );
        support::settle_main_button(cx, handle);
        assert!(!press_done(cx), "a press that means Done closes it");
        assert_eq!(github.writes().len(), 1);
    }

    #[gpui_kit::test]
    fn after_a_review_was_sent_the_verdict_and_the_summary_are_not_kept(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()]);
        let Reviewer {
            github: _github,
            handle,
            environment,
            ..
        } = reviewer(cx, github, None);
        write_line(cx, handle, FIRST);
        prepare(cx, handle, "comment", Some("Sent words."));
        preview(cx, handle);
        confirm(cx, handle);
        close_dialog(cx, handle);

        let (mut restarted, handle) = restart(cx, &environment);
        begin_submission(&mut restarted, handle);
        restarted
            .update_window(handle, |_, window, _| {
                assert_eq!(verdict_words(window), "Verdict");
                assert_eq!(summary_of(window), "");
            })
            .unwrap();
    }
}

mod narrow_panel {
    use super::*;

    /// Scroll the panel until `target` lies inside its scrolling body.
    fn scroll_to(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        what: &str,
        target: impl Fn(&gpui_kit::Window) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>>,
    ) {
        for _ in 0..24 {
            let seen = cx
                .update_window(handle, |_, window, _| {
                    let body = window.find("proofread-finish-body").bounds();
                    target(window).is_some_and(|target| {
                        target.top() >= body.top() && target.bottom() <= body.bottom()
                    })
                })
                .expect("look for the target");
            if seen {
                return;
            }
            cx.update_window(handle, |_, window, cx| {
                window.scroll(
                    "proofread-finish-body",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(-60.),
                    )),
                    cx,
                );
                window.render_frame(cx);
            })
            .expect("scroll the panel");
        }
        panic!("{what} can be reached by scrolling the panel");
    }

    fn summary_field(window: &gpui_kit::Window) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
        window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Summary of the review"))
            .map(|input| input.bounds())
    }

    fn settle_frames(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
    }

    #[gpui_kit::test]
    fn in_the_shortest_window_the_verdict_opens_at_the_top_of_the_scrolling_body(
        cx: &mut TestAppContext,
    ) {
        let Reviewer {
            handle,
            github: _github,
            environment: _environment,
        } = reviewer(cx, GitHub::serving([pull_request()]), None);
        let minimum = cx.update(|cx| proofread::min_window_size(cx));
        cx.simulate_window_resize(handle, minimum);
        settle_frames(cx, handle);
        begin_submission(cx, handle);
        settle_frames(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let body = window.find("proofread-finish-body").bounds();
            for verdict in ["comment", "approve", "request-changes"] {
                let row = window
                    .find(format!("proofread-finish-verdict/{verdict}"))
                    .bounds();
                assert!(
                    row.top() >= body.top() && row.bottom() <= body.bottom(),
                    "{verdict} is seen on opening: {row:?} in {body:?}"
                );
            }
        })
        .unwrap();
        choose(cx, handle, "approve");
    }

    #[gpui_kit::test]
    fn at_the_minimum_window_and_zoomed_the_panel_takes_the_window_and_the_way_back_keeps_everything(
        cx: &mut TestAppContext,
    ) {
        let github = GitHub::serving([pull_request()]);
        let Reviewer {
            handle,
            environment: _environment,
            ..
        } = reviewer(cx, github, None);
        write_with(cx, handle, "shift-c", FIRST);
        let default_font = cx.update(|cx| gpui_kit::component::Theme::global(cx).font_size);
        for base_font in [16., 20., 24.] {
            cx.update(|cx| {
                gpui_kit::component::Theme::update(cx, |theme| {
                    theme.font_size = gpui_kit::px(base_font)
                })
            });
            let minimum = cx.update(|cx| proofread::min_window_size(cx));
            cx.simulate_window_resize(handle, minimum);
            settle_frames(cx, handle);
            begin_submission(cx, handle);
            if base_font == 16. {
                choose(cx, handle, "request-changes");
                scroll_to(cx, handle, "the summary", summary_field);
                // The pointer goes to the field's corner: the tooltip of the
                // verdict would otherwise sit over its middle.
                cx.update_window(handle, |_, window, cx| {
                    let field = summary_field(window).expect("the summary field");
                    let at = gpui_kit::point(
                        field.left() + gpui_kit::px(20.),
                        field.top() + gpui_kit::px(15.),
                    );
                    window.pointer_down(at, MouseButton::Left, cx);
                    window.pointer_up(at, MouseButton::Left, cx);
                    window.render_frame(cx);
                })
                .expect("click the summary");
                type_text(cx, handle, "Needs a second look");
                scroll_to(cx, handle, "the tick", |window| {
                    window
                        .try_find("proofread-finish-tick/finding-1")
                        .map(|tick| tick.bounds())
                });
                click(cx, handle, "proofread-finish-tick/finding-1");
                settle_frames(cx, handle);
            }
            cx.update_window(handle, |_, window, _| {
                let viewport = window.viewport_size();
                let panel = window.find("proofread-finish").bounds();
                assert!(
                    panel.left() <= gpui_kit::px(1.)
                        && panel.right() >= viewport.width - gpui_kit::px(1.)
                        && panel.right() <= viewport.width + gpui_kit::px(1.),
                    "at {base_font}px the panel takes the window's width: {panel:?} in {viewport:?}"
                );
                for id in [
                    "proofread-finish-close",
                    "proofread-finish-verdict/comment",
                    "proofread-finish-verdict/approve",
                    "proofread-finish-verdict/request-changes",
                    "proofread-finish-send",
                ] {
                    let bounds = window.find(id).bounds();
                    assert!(
                        bounds.left() >= gpui_kit::px(-1.)
                            && bounds.right() <= viewport.width + gpui_kit::px(1.),
                        "at {base_font}px {id} lies inside the window: {bounds:?} in {viewport:?}"
                    );
                }
                assert_eq!(summary_of(window), "Needs a second look");
            })
            .expect("the panel at the minimum window");
            click(cx, handle, "proofread-finish-close");
            settle_until(cx, handle, |window| {
                window.try_find("proofread-finish").is_none()
            });
            cx.update_window(handle, |_, window, _| {
                let diff = window.find("proofread-main-area").bounds();
                assert!(
                    diff.size.width >= window.viewport_size().width - gpui_kit::px(2.),
                    "the diff has the window again: {diff:?}"
                );
            })
            .expect("back at the diff");
            begin_submission(cx, handle);
            cx.update_window(handle, |_, window, _| {
                assert_eq!(
                    label_of(window, "proofread-finish-verdict-label").as_deref(),
                    Some("Verdict"),
                    "the verdict is asked for again"
                );
                assert_eq!(
                    summary_of(window),
                    "Needs a second look",
                    "the summary is kept"
                );
                assert_eq!(
                    window.find("proofread-finish-tick/finding-1").checked(),
                    Some(false),
                    "the tick that was taken off stays off"
                );
            })
            .expect("everything is kept");
            close_dialog(cx, handle);
        }
        cx.update(|cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = default_font)
        });
    }
}

mod decisive_journey {
    use super::*;
    use proofread_github_standin::{Discussion, ReviewComment, Waiting};

    const GITHUB_REMOTE: &str = "https://github.com/octo/proofread.git";
    const THREAD_REPLIES: &str = "/repos/octo/proofread/pulls/12/comments/1001/replies";
    const LINE_WORDS: &str = "LINE: why are there two readers?";
    const FILE_WORDS: &str = "FILE: this file needs an owner.";
    const CHANGE_WORDS: &str = "CHANGE: split this change up.";
    const HALF_WORDS: &str = "HALF: not finished";
    const REPLY_WORDS: &str = "REPLY: the second reader is for the cache.";

    fn repository_with_remote() -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(directory.path(), &options).expect("a new repository");
        std::fs::write(directory.path().join("notes.txt"), "alpha\n").expect("a file");
        let mut index = repository.index().expect("an index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage the file");
        let tree = repository
            .find_tree(index.write_tree().expect("a tree"))
            .expect("the tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Add notes",
                &tree,
                &[],
            )
            .expect("a commit");
        repository
            .remote("origin", GITHUB_REMOTE)
            .expect("a remote");
        directory
    }

    fn one_thread() -> Discussion {
        Discussion {
            review_comments: vec![ReviewComment {
                id: 1001,
                in_reply_to: None,
                path: "src/lib.rs",
                line: Some(2),
                original_line: 2,
                side: "RIGHT",
                commit: HEAD_SHA,
                original_commit: HEAD_SHA,
                subject: "line",
                author: "ada",
                body: "Why two readers here?",
                created_at: "2026-01-02T03:04:05Z",
            }],
            conversation: vec![],
            reviews: vec![],
            ..Discussion::default()
        }
    }

    fn sees(window: &gpui_kit::Window, label: &str) -> bool {
        support::find_all_by_name(window, label)
            .iter()
            .any(|element| element.visible())
    }

    fn shown(window: &gpui_kit::Window, id: &str) -> bool {
        window
            .try_find(id.to_owned())
            .is_some_and(|element| element.visible())
    }

    fn in_the_diff(window: &gpui_kit::Window, id: &str) -> bool {
        let Some(element) = window.try_find(id.to_owned()) else {
            return false;
        };
        let diff = window.find("diff-body").bounds();
        let card = element.bounds();
        element.visible() && card.top() >= diff.top() && card.top() < diff.bottom()
    }

    fn composer_text(window: &gpui_kit::Window) -> Option<String> {
        window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Finding text"))
            .map(|input| input.value().unwrap_or_default().to_owned())
    }

    fn open_repository_at(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        repository: &tempfile::TempDir,
    ) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            support::run_command(window, cx, "switch repository");
            window.render_frame(cx);
            support::click_picker_input(window, cx);
            window.input(repository.path().to_string_lossy().as_ref(), cx);
            window.click("proofread-repository-open", cx);
        })
        .expect("open the repository");
        settle_until(cx, handle, |window| {
            window
                .try_find("proofread-sidebar-ref/refs/heads/main")
                .is_some()
        });
    }

    #[gpui_kit::test]
    fn from_the_waiting_list_to_a_second_submission_across_a_restart(cx: &mut TestAppContext) {
        let github = GitHub::serving([pull_request()])
            .with_waiting(
                "octo",
                "proofread",
                vec![Waiting {
                    number: 12,
                    title: "Add the pull request reader",
                    author: "ada",
                }],
            )
            .with_discussion("octo", "proofread", 12, one_thread());
        let environment = Environment::new(github.url());
        let (handle, view) = open(cx, &environment);
        connect_account(cx, &view);

        let repository = repository_with_remote();
        open_repository_at(cx, handle, &repository);
        settle_until(cx, handle, |window| {
            label_of(window, "proofread-review-switch").as_deref() == Some("Reviews · 1 needs you")
        });
        click(cx, handle, "proofread-review-switch");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-waiting-choice/12").as_deref(),
                Some("#12 Add the pull request reader · Requested · ada")
            );
        })
        .unwrap();

        click(cx, handle, "proofread-waiting-choice/12");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-file-indicator").is_some()
                && window.try_find("proofread-write-finding").is_some()
        });
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-review-title").as_deref(),
                Some("Add the pull request reader")
            );
            assert!(
                !shown(window, "proofread-sidebar-ref/refs/heads/main"),
                "opening a review collapses the sidebar"
            );
            assert!(support::is_chosen(
                window,
                "proofread-files-view-continuous"
            ));
            assert!(sees(window, "Collapse src/lib.rs"));
            assert!(sees(window, "Collapse docs/notes.md"));
        })
        .unwrap();

        press(cx, handle, "]");
        press(cx, handle, "r");
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(400.),
                )),
                cx,
            );
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                sees(window, "Expand src/lib.rs"),
                "the marked file collapsed"
            );
            assert!(sees(window, "Collapse docs/notes.md"), "the other is open");
            let total = label_of(window, "proofread-files-coverage").expect("the total");
            assert!(total.contains("1 by you"), "{total}");
        })
        .unwrap();
        press(cx, handle, "[");

        write_line(cx, handle, LINE_WORDS);
        cx.update_window(handle, |_, window, _| {
            assert!(in_the_diff(window, "proofread-finding/finding-1"));
        })
        .unwrap();
        write_with(cx, handle, "shift-c", FILE_WORDS);
        write_with(cx, handle, "whole change", CHANGE_WORDS);
        cx.update_window(handle, |_, window, _| {
            for id in ["finding-1", "finding-2"] {
                assert!(
                    in_the_diff(window, &format!("proofread-finding/{id}")),
                    "{id}"
                );
            }
            assert!(shown(window, "proofread-whole-change"), "pinned at the top");
            assert!(shown(window, "proofread-finding/finding-3"));
            assert!(window.try_find("proofread-composer").is_none());
        })
        .unwrap();

        press(cx, handle, "c");
        type_text(cx, handle, HALF_WORDS);
        press(cx, handle, "escape");
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find("proofread-composer").is_none(), "closed");
        })
        .unwrap();
        press(cx, handle, "c");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(composer_text(window).as_deref(), Some(HALF_WORDS));
        })
        .unwrap();
        press(cx, handle, "escape");

        press(cx, handle, "t");
        settle_until(cx, handle, |window| {
            shown(window, "proofread-thread/github/1001")
        });
        click(cx, handle, "proofread-thread-reply/github/1001");
        type_text(cx, handle, REPLY_WORDS);
        cx.update_window(handle, |_, window, _| {
            assert!(
                in_the_diff(window, "proofread-reply-editor"),
                "the reply is written under its thread, in the diff"
            );
            assert!(in_the_diff(window, "proofread-thread/github/1001"));
        })
        .unwrap();
        press(cx, handle, "secondary-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-confirmation").is_some()
        });
        assert!(
            github.writes().is_empty(),
            "nothing before the confirmation"
        );
        press(cx, handle, "secondary-shift-enter");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-reply-editor").is_none()
                && window
                    .find("proofread-thread/github/1001")
                    .label()
                    .unwrap_or_default()
                    .contains(REPLY_WORDS)
        });
        let writes = github.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert_eq!(writes[0].target, THREAD_REPLIES);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(writes[0].body.as_deref().unwrap()).unwrap(),
            serde_json::json!({"body": REPLY_WORDS})
        );
        assert!(github.review_posts().is_empty(), "a reply is not a review");

        begin_submission(cx, handle);
        click(cx, handle, "proofread-finish-tick/finding-2");
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                window.find("proofread-finish-tick/finding-1").checked(),
                Some(true)
            );
            assert_eq!(
                window.find("proofread-finish-tick/finding-2").checked(),
                Some(false)
            );
            assert_eq!(
                window.find("proofread-finish-tick/finding-3").checked(),
                Some(true)
            );
            assert_eq!(
                label_of(window, "proofread-finish-verdict-label").as_deref(),
                Some("Verdict"),
                "no verdict is chosen for the reviewer"
            );
            assert_eq!(window.find("proofread-finish-send").disabled(), Some(true));
        })
        .unwrap();
        choose(cx, handle, "request-changes");
        write_summary(cx, handle, "Please look.");
        preview(cx, handle);
        cx.update_window(handle, |_, window, _| {
            let lines = label_of(window, "proofread-finish-lines").expect("comments on lines");
            assert!(lines.starts_with("Comments on lines"), "{lines}");
            let body = label_of(window, "proofread-finish-body-group").expect("the body group");
            assert!(body.starts_with("Added to the review body"), "{body}");
            assert_eq!(
                window.find("proofread-finish-send").label(),
                Some("Request changes · 2 findings")
            );
        })
        .unwrap();
        confirm(cx, handle);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-finish-accepted").as_deref(),
                Some("Your private findings are kept. See the publication history for exactly what was sent."),
                "the receipt is short; the history holds what was sent"
            );
        })
        .unwrap();

        assert_eq!(
            posted(&github),
            vec![serde_json::json!({
                "commit_id": HEAD_SHA,
                "event": "REQUEST_CHANGES",
                "body": format!("Please look.\n\n{CHANGE_WORDS}"),
                "comments": [{
                    "path": "docs/notes.md",
                    "line": 1,
                    "side": "RIGHT",
                    "body": LINE_WORDS,
                }],
            })]
        );
        let everything = everything_received(&github);
        for left_out in [FILE_WORDS, HALF_WORDS] {
            assert!(!everything.contains(left_out), "{left_out} was not ticked");
        }
        close_dialog(cx, handle);

        support::run_command_via(cx, handle, "Agent handoff…");
        settle_until(cx, handle, |window| {
            handoff_preview(window).contains(LINE_WORDS)
        });
        click(cx, handle, "proofread-finish-handoff-tick/finding-3");
        settle_until(cx, handle, |window| {
            let text = handoff_preview(window);
            text.contains(LINE_WORDS) && !text.contains(CHANGE_WORDS)
        });
        cx.update_window(handle, |_, window, _| {
            let text = handoff_preview(window);
            assert!(
                text.contains(FILE_WORDS),
                "the file finding GitHub left out"
            );
            assert!(text.contains(HEAD_SHA) && text.contains(BASE_SHA), "{text}");
            assert!(!text.contains("Please look."), "no GitHub summary");
        })
        .unwrap();
        close_dialog(cx, handle);
        assert_eq!(github.review_posts().len(), 1, "a handoff sends nothing");

        press(cx, handle, "]");
        cx.update_window(handle, |_, window, cx| {
            support::choose_reading(window, cx, "proofread-files-view-single");
            support::choose_reading(window, cx, "proofread-diff-layout-split");
        })
        .expect("choose how the diff is read");
        cx.run_until_parked();
        show_draft(cx, handle);
        let place = cx
            .update_window(handle, |_, window, _| {
                assert!(support::is_chosen(window, "proofread-files-view-single"));
                assert!(support::is_chosen(window, "proofread-diff-layout-split"));
                reading_position(window)
            })
            .unwrap();
        assert_eq!(place.0.as_deref(), Some("File 2 of 2"), "{place:?}");
        let writes_before_restart = github.writes().len();

        let mut app = cx.new_app();
        let (reopened, view) = open(&mut app, &environment);
        connect_account(&mut app, &view);
        settle_until(&mut app, reopened, |window| {
            window.try_find("proofread-file-indicator").is_some()
                && window.try_find("proofread-findings-tab").is_some()
        });

        app.update_window(reopened, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-review-title").as_deref(),
                Some("Add the pull request reader")
            );
            assert_eq!(reading_position(window), place, "the same file and change");
            assert!(support::is_chosen(window, "proofread-files-view-single"));
            assert!(support::is_chosen(window, "proofread-diff-layout-split"));
            assert!(
                window.try_find("proofread-findings-tab").is_some(),
                "the tab"
            );
        })
        .unwrap();

        app.update_window(reopened, |_, window, _| {
            assert_eq!(support::finding_rows(window).len(), 3);
            assert!(draft_row(window, LINE_WORDS).contains("On GitHub since "));
            assert!(draft_row(window, FILE_WORDS).contains("Not sent"));
            assert!(draft_row(window, CHANGE_WORDS).contains("On GitHub since "));
            let writing = support::writing_rows(window);
            assert_eq!(writing.len(), 1, "{writing:?}");
            assert!(writing[0].contains("Unfinished draft"), "{}", writing[0]);
        })
        .unwrap();

        assert_eq!(is_ticked(&mut app, reopened, "finding-2"), Some(false));
        assert!(is_held_back(&mut app, reopened, "finding-1"));
        assert!(is_held_back(&mut app, reopened, "finding-3"));
        support::run_command_via(&mut app, reopened, "Agent handoff…");
        settle_until(&mut app, reopened, |window| {
            window
                .try_find("proofread-finish-handoff-tick/finding-3")
                .is_some()
        });
        app.update_window(reopened, |_, window, _| {
            for (id, ticked) in [
                ("finding-1", true),
                ("finding-2", true),
                ("finding-3", false),
            ] {
                assert_eq!(
                    window
                        .find(format!("proofread-finish-handoff-tick/{id}"))
                        .checked(),
                    Some(ticked),
                    "the handoff's own tick of {id}"
                );
            }
        })
        .unwrap();
        close_dialog(&mut app, reopened);

        open_history(&mut app, reopened);
        app.update_window(reopened, |_, window, _| {
            assert!(says(window, "Sent to GitHub · confirmed by GitHub · 20"));
            assert!(says(
                window,
                &format!("Verdict: Request changes · head {HEAD_SHA} · base {BASE_SHA}")
            ));
        })
        .unwrap();
        close_history(&mut app, reopened);
        assert_eq!(
            github.writes().len(),
            writes_before_restart,
            "the restart sent nothing"
        );

        put_back(&mut app, reopened, "finding-2");
        choose(&mut app, reopened, "comment");
        write_summary(&mut app, reopened, "Second pass.");
        preview(&mut app, reopened);
        confirm(&mut app, reopened);
        let second = posted(&github);
        assert_eq!(second.len(), 2, "{second:?}");
        let body = second[1]["body"].as_str().expect("a body");
        assert!(body.starts_with("Second pass."), "{body}");
        assert!(body.contains(FILE_WORDS), "{body}");
        for sent_before in [LINE_WORDS, CHANGE_WORDS] {
            assert!(!body.contains(sent_before), "{sent_before} again: {body}");
        }
        assert_eq!(second[1]["commit_id"], HEAD_SHA);
        assert_eq!(second[1]["event"], "COMMENT");
        assert!(
            second[1]["comments"]
                .as_array()
                .is_none_or(|comments| comments.is_empty()),
            "no line comment again: {:?}",
            second[1]
        );
    }
}

#[gpui_kit::test]
fn the_verdict_buttons_show_the_keys_the_keymap_binds(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    begin_submission(cx, handle);
    for (verdict, key, chosen) in [
        ("comment", "1", "Verdict: Comment"),
        ("approve", "2", "Verdict: Approve"),
        ("request-changes", "3", "Verdict: Request changes"),
    ] {
        cx.update_window(handle, |_, window, _| {
            assert!(
                window
                    .find(format!("proofread-finish-verdict/{verdict}"))
                    .description()
                    .is_some_and(|tip| tip.ends_with(&format!("\u{b7} {key}"))),
                "the {verdict} button names its key in its tooltip"
            );
            assert!(
                window
                    .try_find(format!("proofread-finish-verdict-key/{verdict}"))
                    .is_none(),
                "the key is not drawn beside the label"
            );
        })
        .unwrap();
        press(cx, handle, key);
        cx.update_window(handle, |_, window, _| {
            assert_eq!(
                label_of(window, "proofread-finish-verdict-label").as_deref(),
                Some(chosen),
                "pressing {key} chooses the verdict its button shows it for"
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn a_finding_is_shown_as_markdown_in_the_finish_panel_and_drawing_it_reaches_nowhere(
    cx: &mut TestAppContext,
) {
    let listener = support::markdown::watch_for_fetches(cx);
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        handle,
        environment: _environment,
        ..
    } = reviewer(cx, github, None);
    let words = support::markdown::words_with_image(&listener);
    write_line(cx, handle, &words);
    begin_submission(cx, handle);
    const ROW: &str = "proofread-finish-finding/finding-1";
    settle_until(cx, handle, |window| {
        !support::markdown::painted_under(window, ROW).is_empty()
    });
    cx.update_window(handle, |_, window, _| {
        let painted = support::markdown::painted_under(window, ROW);
        assert!(
            painted
                .iter()
                .any(|text| text.trim() == support::markdown::WORDS_SHOWN),
            "the words are drawn without their marks: {painted:?}"
        );
        assert!(
            painted.iter().all(|text| !text.contains("**")),
            "{painted:?}"
        );
        assert!(
            support::markdown::underlines_in(window, ROW) >= 2,
            "the web link and the autolink are underlined"
        );
        assert!(
            label_of(window, ROW)
                .expect("the row")
                .contains("**bold** and [a link](https://example.com)"),
            "a screen reader is given the words as they were written"
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::markdown::shows_raw_html_as_text(&support::markdown::painted_under(
                window, ROW
            )),
            "raw HTML is shown as text, not drawn"
        );
    })
    .unwrap();
    assert!(
        !support::markdown::was_dialed(&listener),
        "the image address was never asked for"
    );
    assert_eq!(cx.opened_url(), None);
}
