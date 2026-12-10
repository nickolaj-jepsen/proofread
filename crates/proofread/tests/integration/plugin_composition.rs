//! UI integration tests: three distinct, separately installed packages in one
//! review, each playing exactly one role.
//!
//! - the forge provider is the bundled GitHub package, reading a pull request
//!   opened by URL from the local GitHub helper;
//! - the comparison viewer is `fixtures/text-viewer-plugin`, installed manually
//!   and chosen by the reviewer for a file of that same pull request;
//! - the handoff formatter is the bundled Markdown package.
//!
//! These tests cover the trusted plugin contract: packages compose, unload and
//! fail independently, and none of it costs the reviewer's draft. They are not
//! adversarial isolation tests.

use crate::support;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};
use proofread_github_standin::{Discussion, GitHub, ReviewComment};
use support::plugins::*;

const VIEWER_ID: &str = "dev.proofread.example.text-viewer";
const VIEWER_TOOL: &str = "line-stats";
const FINDING: &str = "COMPOSED: why is there a second reader?";

/// The viewer's answer for `src/lib.rs`, from the fixture's documented data
/// (one line before, two after, one line gained).
const VIEWER_SUMMARY: &str = "src/lib.rs: line statistics · 1 lines → 2 lines (+1 -0)";

/// Move to the library, which the file tree lists after the notes: the viewer's
/// summary and the findings below are about it.
fn on_the_library(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
    press(cx, handle, "]");
}

/// Open the pull request, choose the viewer's result for the library, write
/// one finding and select it for the handoff.
fn compose(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
    open_pull_request(cx, handle);
    on_the_library(cx, handle);
    click(
        cx,
        handle,
        &format!("proofread-comparison-tool/{VIEWER_TOOL}"),
    );
    settle_until(cx, handle, |window| {
        visible(window, "proofread-plugin-comparison-summary")
    });
    write_line(cx, handle, FINDING);
    show_draft(cx, handle);
}

/// The viewer's result for the library is on screen.
fn assert_viewer_shows(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-plugin-comparison-summary").as_deref(),
            Some(VIEWER_SUMMARY)
        );
        assert_eq!(
            label_of(window, "proofread-plugin-comparison-provider").as_deref(),
            Some("Provided by the plugin Example text viewer"),
            "the result says which package computed it"
        );
    })
    .unwrap();
}

/// The handoff of the selected finding is produced by the formatter package and
/// names this review's repository and exact revisions.
fn assert_handoff_exports(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| preview_of(window).contains(FINDING));
    cx.update_window(handle, |_, window, _| {
        let text = preview_of(window);
        for wanted in [
            FINDING,
            "src/lib.rs",
            "octo/proofread",
            "#12",
            "Add the pull request reader",
            BASE_SHA,
            HEAD_SHA,
            MERGE_BASE_SHA,
        ] {
            assert!(
                text.contains(wanted),
                "the handoff holds {wanted:?}:\n{text}"
            );
        }
        let format = label_of(window, "proofread-finish-handoff-format").unwrap();
        assert!(
            format.contains("Markdown") && format.contains(MARKDOWN_ID),
            "the handoff names its formatter package: {format}"
        );
    })
    .unwrap();
    press(cx, handle, "escape");
}

/// The review is open and readable through the built-in text comparison.
fn assert_review_readable(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-review-title").as_deref(),
            Some("Add the pull request reader")
        );
        assert!(visible(window, "proofread-file-indicator"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn three_distinct_packages_serve_one_review(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url()).with_manual(&["text-viewer-plugin"]);
    let (handle, _view) = open(cx, &environment);
    load_in_sheet(cx, handle, VIEWER_ID);
    compose(cx, handle);

    // The forge package supplied the review, and the window names it.
    cx.update_window(handle, |_, window, cx| {
        let title = label_of(window, "proofread-review-title").unwrap_or_default();
        assert!(title.contains("Add the pull request reader"), "{title}");
        // The source is named in the palette, not in the title bar.
        assert!(window.try_find("proofread-context").is_none());
        assert_eq!(
            support::command_label(window, cx, "source: github", "source/github").as_deref(),
            Some("Source: GitHub")
        );
        // The viewer package computed its result, and names itself.
        assert_eq!(
            label_of(window, "proofread-plugin-comparison-provider").as_deref(),
            Some("Provided by the plugin Example text viewer")
        );
    })
    .unwrap();
    // The private finding is in the draft, in both selections.
    assert_eq!(ticks_of(cx, handle, "finding-1"), (Some(true), Some(true)));

    // The formatter package produced the export of that finding from this
    // review, and the viewer's result is still on screen.
    assert_viewer_shows(cx, handle);
    assert_handoff_exports(cx, handle);
    assert!(
        github.writes().is_empty(),
        "nothing was sent anywhere: {:?}",
        github.writes()
    );
    assert!(
        !environment.review_files().is_empty(),
        "the draft is on disk"
    );
}

/// A composed review whose three packages are all loaded and in use.
struct Composed {
    github: GitHub,
    environment: Environment,
    handle: gpui_kit::AnyWindowHandle,
    _view: gpui_kit::Entity<proofread::Proofread>,
}

fn composed(cx: &mut TestAppContext, environment: impl FnOnce(String) -> Environment) -> Composed {
    let github = GitHub::serving([pull_request()]);
    let environment = environment(github.url());
    let (handle, view) = open(cx, &environment);
    load_in_sheet(cx, handle, VIEWER_ID);
    compose(cx, handle);
    Composed {
        github,
        environment,
        handle,
        _view: view,
    }
}

fn with_viewer(api: String) -> Environment {
    Environment::new(api).with_manual(&["text-viewer-plugin"])
}

#[gpui_kit::test]
fn disabling_the_viewer_keeps_the_draft_the_formatter_and_the_review(cx: &mut TestAppContext) {
    let Composed {
        environment,
        handle,
        github,
        ..
    } = composed(cx, with_viewer);
    let before = environment.review_files();
    assert!(!before.is_empty());

    disable_in_sheet(cx, handle, VIEWER_ID);

    cx.update_window(handle, |_, window, _| {
        assert!(
            !visible(window, "proofread-plugin-comparison-summary"),
            "the viewer's result left with the viewer"
        );
        assert!(
            window
                .try_find(format!("proofread-comparison-tool/{VIEWER_TOOL}"))
                .is_none(),
            "its tool is no longer offered"
        );
    })
    .unwrap();
    assert_review_readable(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            visible_label(window, "fn two_reader() {}"),
            "the changed line is readable through the built-in text comparison"
        );
    })
    .unwrap();
    assert_handoff_exports(cx, handle);
    assert_eq!(
        environment.review_files(),
        before,
        "draft, selections, coverage and publications are byte-identical"
    );
    assert!(github.writes().is_empty());

    // Loading it again offers its tool again.
    load_in_sheet(cx, handle, VIEWER_ID);
    click(
        cx,
        handle,
        &format!("proofread-comparison-tool/{VIEWER_TOOL}"),
    );
    settle_until(cx, handle, |window| {
        visible(window, "proofread-plugin-comparison-summary")
    });
    assert_viewer_shows(cx, handle);
    assert_eq!(environment.review_files(), before);
}

#[gpui_kit::test]
fn disabling_the_formatter_says_no_format_is_available_and_keeps_the_rest(cx: &mut TestAppContext) {
    let Composed {
        environment,
        handle,
        ..
    } = composed(cx, with_viewer);
    let before = environment.review_files();

    disable_in_sheet(cx, handle, MARKDOWN_ID);

    assert_review_readable(cx, handle);
    assert_viewer_shows(cx, handle);
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        visible(window, "proofread-finish-handoff-format")
    });
    cx.update_window(handle, |_, window, _| {
        let format = label_of(window, "proofread-finish-handoff-format").unwrap();
        assert!(
            format.starts_with("No handoff format is available"),
            "{format}"
        );
        assert!(preview_of(window).is_empty(), "nothing is previewed");
    })
    .unwrap();
    press(cx, handle, "escape");
    assert_viewer_shows(cx, handle);
    assert_eq!(
        ticks_of(cx, handle, "finding-1").1,
        Some(true),
        "the selection is kept"
    );
    assert_eq!(environment.review_files(), before);

    load_in_sheet(cx, handle, MARKDOWN_ID);
    assert_handoff_exports(cx, handle);
    assert_eq!(environment.review_files(), before);
}

#[gpui_kit::test]
fn disabling_the_forge_provider_closes_the_review_view_but_not_the_draft_or_the_others(
    cx: &mut TestAppContext,
) {
    let Composed {
        environment,
        handle,
        github,
        ..
    } = composed(cx, with_viewer);
    let before = environment.review_files();

    disable_in_sheet(cx, handle, GITHUB_ID);

    // The review was the forge package's: the workspace says so and shows no
    // review, and nothing of the viewer's remains for a review nobody can see.
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-forge-unloaded").as_deref(),
            Some(
                "The plugin that supplied github is no longer loaded. Open the built-in sample \
                 review to continue."
            )
        );
        assert!(!visible(window, "proofread-review-title"));
        assert!(!visible(window, "proofread-plugin-comparison-summary"));
        // The viewer and the formatter packages are untouched.
        assert!(visible(
            window,
            &format!("proofread-plugin-view/{VIEWER_ID}")
        ));
    })
    .unwrap();
    assert_eq!(
        environment.review_files(),
        before,
        "the draft and its selections are byte-identical"
    );

    // Loading the provider again and opening the same pull request brings the
    // review back with its finding, and the other two packages work on it.
    load_in_sheet(cx, handle, GITHUB_ID);
    open_pull_request(cx, handle);
    on_the_library(cx, handle);
    click(
        cx,
        handle,
        &format!("proofread-comparison-tool/{VIEWER_TOOL}"),
    );
    settle_until(cx, handle, |window| {
        visible(window, "proofread-plugin-comparison-summary")
    });
    assert_viewer_shows(cx, handle);
    show_draft(cx, handle);
    assert_eq!(ticks_of(cx, handle, "finding-1").1, Some(true));
    assert_handoff_exports(cx, handle);
    assert_eq!(environment.review_files(), before);
    assert!(github.writes().is_empty());
}

/// Everything but the viewer keeps working while the viewer's computation
/// throws, and the draft is untouched.
#[gpui_kit::test]
fn a_viewer_that_throws_fails_alone(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    // The fixture refuses a contract version other than the one it was written
    // for, as a package written for another version of the contract would.
    let environment = Environment::new(github.url()).with_manual(&["text-viewer-plugin"]);
    let environment = environment.with_manual_changed(
        "text-viewer-plugin",
        "const CONTRACT = 2;",
        "const CONTRACT = 3;",
    );
    let (handle, _view) = open(cx, &environment);
    load_in_sheet(cx, handle, VIEWER_ID);
    open_pull_request(cx, handle);
    on_the_library(cx, handle);
    write_line(cx, handle, FINDING);
    show_draft(cx, handle);
    let before = environment.review_files();

    click(
        cx,
        handle,
        &format!("proofread-comparison-tool/{VIEWER_TOOL}"),
    );
    settle_until(cx, handle, |window| {
        visible(window, "proofread-plugin-comparison-error")
    });
    cx.update_window(handle, |_, window, _| {
        let message = label_of(window, "proofread-plugin-comparison-error").unwrap();
        assert!(
            message.starts_with("The comparison tool failed:")
                && message.contains("unsupported comparison contract 2"),
            "{message}"
        );
        assert!(
            !message.contains("\n") && !message.contains(".js"),
            "no stack or local path: {message}"
        );
        assert!(!visible(window, "proofread-plugin-comparison-summary"));
    })
    .unwrap();

    // The built-in comparison is one click away, and reads the same file.
    click(cx, handle, "proofread-comparison-tool-text");
    cx.update_window(handle, |_, window, _| {
        assert!(visible_label(window, "fn two_reader() {}"));
    })
    .unwrap();

    // The forge package's review and the formatter's export are unaffected.
    assert_review_readable(cx, handle);
    assert_handoff_exports(cx, handle);
    assert_eq!(environment.review_files(), before);
}

/// A formatter whose document the host refuses fails alone: the reviewer is
/// told, the viewer and the review work, and the draft and selection stay.
#[gpui_kit::test]
fn a_formatter_that_answers_badly_fails_alone(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url())
        .with_manual(&["text-viewer-plugin"])
        .with_bundled_changed(|bundled| {
            rewrite_script(
                &bundled.join("markdown-handoff"),
                "const DOCUMENT_SCHEMA = \"proofread.handoff-document/1\";",
                "const DOCUMENT_SCHEMA = \"proofread.handoff-document/9\";",
            );
        });
    let (handle, _view) = open(cx, &environment);
    load_in_sheet(cx, handle, VIEWER_ID);
    compose(cx, handle);
    let before = environment.review_files();

    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| {
        visible(window, "proofread-finish-handoff-failed")
    });
    cx.update_window(handle, |_, window, _| {
        let failed = label_of(window, "proofread-finish-handoff-failed").unwrap();
        assert!(failed.contains("handoff-document/9"), "{failed}");
        assert!(
            preview_of(window).is_empty(),
            "nothing is previewed or copied"
        );
    })
    .unwrap();
    press(cx, handle, "escape");

    assert_viewer_shows(cx, handle);
    assert_review_readable(cx, handle);
    assert_eq!(ticks_of(cx, handle, "finding-1").1, Some(true));
    assert_eq!(environment.review_files(), before);
}

// ---------------------------------------------------------------------------
// A provider that does not support every operation, said honestly
// ---------------------------------------------------------------------------

const EXAMPLE_FORGE_URL: &str = "https://forge.example.test/acme/widgets/pull/7";
const EXAMPLE_FINDING: &str = "EXAMPLE: is this label final?";

#[gpui_kit::test]
fn an_example_provider_that_only_opens_says_what_it_does_not_support(cx: &mut TestAppContext) {
    let environment =
        Environment::new("http://127.0.0.1:9".to_owned()).with_manual(&["forge-example-plugin"]);
    let (handle, _view) = open(cx, &environment);
    load_in_sheet(cx, handle, "dev.proofread.example.forge");
    open_review_at(cx, handle, EXAMPLE_FORGE_URL);

    cx.update_window(handle, |_, window, cx| {
        // Threads are said in the Threads tab.
        window.within("proofread-list-tabs").click(2usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-review-title").as_deref(),
            Some("Fix the widget label")
        );
        assert!(window.try_find("proofread-context").is_none());
        assert_eq!(
            support::command_label(window, cx, "source: example", "source/example-forge")
                .as_deref(),
            Some("Source: Example forge")
        );
        // Nothing failed: the provider was never asked for what it did not
        // declare (it throws if it is).
        assert!(
            window
                .try_find("proofread-forge-failed".to_owned())
                .is_none()
        );
        assert_eq!(
            label_of(window, "proofread-discussion-unsupported").as_deref(),
            Some(
                "Example forge does not support reading a pull request's threads, so none \
                 are shown. The diff is unaffected."
            )
        );
        assert_eq!(
            label_of(window, "proofread-revision-unsupported").as_deref(),
            Some(
                "Example forge cannot say whether this pull request moved, so Proofread does \
                 not check for a newer revision. You keep reading the revisions you opened."
            )
        );
    })
    .unwrap();

    // Everything else works: a private finding, and the handoff of it.
    write_line(cx, handle, EXAMPLE_FINDING);
    show_draft(cx, handle);
    press(cx, handle, "s");
    cx.update_window(handle, |_, window, _| {
        let why = label_of(window, "proofread-finish-destination-reason").expect("a reason");
        assert!(
            why.starts_with("Example forge does not take reviews from Proofread"),
            "{why}"
        );
    })
    .unwrap();
    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| {
        preview_of(window).contains(EXAMPLE_FINDING)
    });
    cx.update_window(handle, |_, window, _| {
        let text = preview_of(window);
        for wanted in ["src/widget.js", "acme/widgets", "Fix the widget label"] {
            assert!(text.contains(wanted), "{wanted}:\n{text}");
        }
    })
    .unwrap();
}

const GITHUB_OPERATIONS: &str = "operations: [\"list\", \"open\", \"threads\", \"reply\", \"revisions\", \"commits\", \"submit\", \"pull\"],";

/// The bundled GitHub package, declaring only `operations`, as a provider that
/// does less would.
fn github_declaring(api: String, operations: &str) -> Environment {
    let operations = format!("operations: {operations},");
    Environment::new(api).with_bundled_changed(move |bundled| {
        rewrite_script(&bundled.join("github"), GITHUB_OPERATIONS, &operations);
    })
}

/// What the endpoint was asked, as paths: the reads GitHub's `open` makes.
fn targets(github: &GitHub) -> Vec<String> {
    github
        .received()
        .into_iter()
        .map(|request| format!("{} {}", request.method, request.target))
        .collect()
}

fn is_open_read(target: &str) -> bool {
    target == "GET /repos/octo/proofread/pulls/12"
        || target.starts_with("GET /repos/octo/proofread/compare/")
        || target.starts_with("GET /repos/octo/proofread/git/trees/")
        || target.starts_with("GET /repos/octo/proofread/contents/")
}

#[gpui_kit::test]
fn a_provider_that_only_opens_is_never_asked_for_the_rest_and_says_so_in_words(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]).with_discussion(
        "octo",
        "proofread",
        12,
        Discussion {
            review_comments: Vec::new(),
            conversation: Vec::new(),
            reviews: Vec::new(),
        },
    );
    let environment = github_declaring(github.url(), "[\"open\"]");
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, "github");
    open_pull_request(cx, handle);
    on_the_library(cx, handle);

    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-review-title".to_owned())
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.within("proofread-list-tabs").click(2usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-discussion-unsupported".to_owned())
            .is_some()
    });

    // Threads: said in words in the Threads tab, with the provider named; not an
    // empty list, a spinner or a failure.
    cx.update_window(handle, |_, window, cx| {
        window.within("proofread-list-tabs").click(2usize, cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            label_of(window, "proofread-discussion-unsupported").as_deref(),
            Some(
                "GitHub does not support reading a pull request's threads, so none are \
                 shown. The diff is unaffected."
            )
        );
        assert!(
            gpui_kit::test::TestQueryExt::find_all_by_role(window, gpui_kit::Role::Tab)
                .iter()
                .any(|tab| tab.label() == Some("Threads")),
            "the tab has no count: not knowing is not the same as zero"
        );
        assert!(!visible(window, "proofread-discussion-loading"));
        assert!(!visible(window, "proofread-discussion-failed"));
        // Revisions: where the reviewer looks for the update check.
        assert_eq!(
            label_of(window, "proofread-revision-unsupported").as_deref(),
            Some(
                "GitHub cannot say whether this pull request moved, so Proofread does not check \
                 for a newer revision. You keep reading the revisions you opened."
            )
        );
        // The check is a palette command only, shown unavailable with the
        // provider's limit as its reason.
        assert!(window.try_find("proofread-revision-check").is_none());
        let row = support::command_label(
            window,
            cx,
            "check for a newer revision",
            "check-for-revisions",
        )
        .expect("the palette lists the check");
        assert!(
            row.contains("GitHub cannot say whether this pull request moved"),
            "{row}"
        );
    })
    .unwrap();

    write_line(cx, handle, FINDING);
    show_draft(cx, handle);
    // The commands themselves ask nothing of the plugin and say the same. The
    // check is unavailable, so choosing its row does nothing and the palette
    // stays open until Esc closes it.
    support::run_command_via(cx, handle, "Check for a newer revision");
    for _ in 0..3 {
        let open = cx
            .update_window(handle, |_, window, _| {
                window.try_find("proofread-picker").is_some()
            })
            .unwrap();
        if !open {
            break;
        }
        press(cx, handle, "escape");
    }
    press(cx, handle, "s");
    cx.update_window(handle, |_, window, _| {
        // The panel opens on the handoff side, with GitHub's shown disabled and
        // the provider's own reason.
        assert!(visible(window, "proofread-finish"), "the panel opens");
        assert!(visible(window, "proofread-finish-handoff-format"));
        assert_eq!(
            window
                .find("proofread-finish-destination/github")
                .disabled(),
            Some(true)
        );
        let why = label_of(window, "proofread-finish-destination-reason").unwrap();
        assert!(
            why.starts_with("GitHub does not take reviews from Proofread"),
            "{why}"
        );
    })
    .unwrap();
    press(cx, handle, "escape");
    let asked = targets(&github);
    assert!(
        asked.iter().all(|target| is_open_read(target)),
        "the plugin was asked only to open, so only open's reads reached GitHub: {asked:?}"
    );
    assert!(github.writes().is_empty());

    // Everything else works: the finding is private, and the handoff has it.
    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| preview_of(window).contains(FINDING));
    cx.update_window(handle, |_, window, _| {
        let text = preview_of(window);
        for wanted in [FINDING, "src/lib.rs", HEAD_SHA] {
            assert!(text.contains(wanted), "{wanted}:\n{text}");
        }
    })
    .unwrap();
    assert!(!environment.review_files().is_empty());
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
            author: "grace",
            body: "Why two readers here?",
            created_at: "2026-01-02T03:04:05Z",
        }],
        conversation: Vec::new(),
        reviews: Vec::new(),
    }
}

#[gpui_kit::test]
fn a_provider_with_threads_but_no_reply_says_so_on_the_thread(cx: &mut TestAppContext) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, one_thread());
    let environment = github_declaring(github.url(), "[\"open\", \"threads\", \"revisions\"]");
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, "github");
    open_pull_request(cx, handle);
    settle_until(cx, handle, |window| {
        visible(window, "proofread-thread/github/1001")
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-thread-no-reply/github/1001").as_deref(),
            Some(
                "GitHub does not support replies from Proofread: there is no way to reply in \
                 this thread from here."
            )
        );
        assert!(!visible(window, "proofread-thread-reply/github/1001"));
    })
    .unwrap();
    press(cx, handle, "t");
    support::run_command_via(cx, handle, "Reply on GitHub…");
    cx.update_window(handle, |_, window, _| {
        assert!(!visible(window, "proofread-reply-editor"));
        assert_eq!(
            label_of(window, "proofread-thread-notice").as_deref(),
            Some(
                "GitHub does not support replies from Proofread, so there is nothing to reply \
                 with here. Your findings and the diff are unaffected."
            )
        );
    })
    .unwrap();
    let asked = targets(&github);
    assert!(
        asked.iter().all(|target| !target.contains("/user")),
        "no reply was prepared: {asked:?}"
    );
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_provider_that_does_not_take_every_verdict_shows_it_unavailable_with_the_reason(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url()).with_bundled_changed(|bundled| {
        rewrite_script(
            &bundled.join("github"),
            "verdicts: [\"comment\", \"approve\", \"request-changes\"],",
            "verdicts: [\"comment\"],",
        );
    });
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, "github");
    open_pull_request(cx, handle);
    write_line(cx, handle, FINDING);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| visible(window, "proofread-finish"));

    cx.update_window(handle, |_, window, _| {
        assert_ne!(
            window.find("proofread-finish-verdict/comment").disabled(),
            Some(true)
        );
        for (token, words) in [
            ("approve", "Approve"),
            ("request-changes", "Request changes"),
        ] {
            let button = window.find(format!("proofread-finish-verdict/{token}"));
            assert_eq!(button.disabled(), Some(true), "{token}");
            assert_eq!(
                button.label().map(str::to_owned),
                Some(format!("Verdict: {words}, not offered by this provider"))
            );
        }
        assert_eq!(
            label_of(window, "proofread-finish-verdicts-unsupported").as_deref(),
            Some(
                "GitHub does not support Approve or Request changes: not offered, so it cannot \
                 be chosen and then refused."
            )
        );
    })
    .unwrap();
    press(cx, handle, "3");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-verdict-label").as_deref(),
            Some("Verdict: none chosen yet")
        );
        assert_eq!(
            label_of(window, "proofread-finish-problem").as_deref(),
            Some(
                "GitHub does not take the verdict Request changes, so it is not offered. Choose \
                 one of the others."
            )
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

// ---------------------------------------------------------------------------
// The published contracts: examples and the bundled integrations
// ---------------------------------------------------------------------------

/// What the host says is registered, as `kind:id`.
fn registered(
    cx: &mut TestAppContext,
    view: &gpui_kit::Entity<proofread::Proofread>,
) -> Vec<String> {
    cx.update(|cx| {
        let host = view.read(cx).extensions().read(cx);
        let mut found = Vec::new();
        found.extend(
            host.forge_providers()
                .iter()
                .map(|entry| format!("forge-provider:{}", entry.id())),
        );
        found.extend(
            host.comparison_tools()
                .iter()
                .map(|entry| format!("comparison-tool:{}", entry.id())),
        );
        found.extend(
            host.grouping_state()
                .provider_id()
                .map(|id| format!("grouping-provider:{id}")),
        );
        found.extend(
            host.file_filters()
                .iter()
                .map(|entry| format!("file-filter:{}", entry.id())),
        );
        found.extend(
            host.finding_actions()
                .iter()
                .map(|entry| format!("finding-action:{}", entry.id())),
        );
        found.extend(
            host.analyzers()
                .iter()
                .map(|entry| format!("analyzer:{}", entry.id())),
        );
        found.extend(
            host.handoff_formats()
                .iter()
                .map(|entry| format!("handoff-format:{}", entry.id())),
        );
        found.sort();
        found
    })
}

#[gpui_kit::test]
fn every_documented_example_loads_through_the_production_loader_and_registers_what_the_docs_say(
    cx: &mut TestAppContext,
) {
    let examples = documented_examples();
    assert!(examples.len() >= 8, "the docs name their examples");
    for example in examples {
        // One package at a time, as a plugin author tries it: installed
        // manually into the plugin directory, approved in the sheet. The
        // bundled packages are installed the same way, so that the same loader
        // and registration path are what is exercised.
        let name = example.package.rsplit('/').next().unwrap();
        let mut app = cx.new_app();
        let environment = Environment::new("http://127.0.0.1:9".to_owned()).without_bundled();
        copy_directory(
            &fixture_or_bundled(&example.package),
            &environment.directory.path().join("plugins").join(name),
        );
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                environment
                    .directory
                    .path()
                    .join("plugins")
                    .join(name)
                    .join("gpui-shell.json"),
            )
            .expect("the package has a manifest"),
        )
        .expect("the manifest is JSON");
        let id = manifest["id"].as_str().expect("an id").to_owned();
        let (handle, view) = open(&mut app, &environment);
        load_in_sheet(&mut app, handle, &id);

        let mut expected: Vec<String> = example
            .registers
            .iter()
            .map(|(kind, id)| format!("{kind}:{id}"))
            .collect();
        expected.sort();
        assert_eq!(
            registered(&mut app, &view),
            expected,
            "{} registers what docs/plugins/README.md says",
            example.package
        );
        app.update(|cx| {
            let host = view.read(cx).extensions().read(cx);
            assert_eq!(
                host.status(&id),
                proofread_extensions::PluginStatus::Loaded,
                "{} is loaded",
                example.package
            );
        });
    }
}

fn fixture_or_bundled(package: &str) -> std::path::PathBuf {
    let (root, name) = package.split_once('/').expect("a repository path");
    match root {
        "plugins" => bundled_plugins().join(name),
        _ => fixture(name),
    }
}

#[gpui_kit::test]
fn the_bundled_integrations_work_the_same_when_installed_manually(cx: &mut TestAppContext) {
    // No bundled directory at all: the GitHub provider and the Markdown
    // formatter are ordinary packages in the plugin directory, approved
    // through the sheet like the viewer. The journey is the same.
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url())
        .with_manual(&["text-viewer-plugin"])
        .with_first_party_installed_manually(&["github", "markdown-handoff"]);
    let (handle, _view) = open(cx, &environment);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !visible(window, &format!("proofread-plugin-view/{GITHUB_ID}")),
            "nothing is loaded before it is approved"
        );
    })
    .unwrap();
    for id in [VIEWER_ID, GITHUB_ID, MARKDOWN_ID] {
        load_in_sheet(cx, handle, id);
    }
    compose(cx, handle);
    assert_viewer_shows(cx, handle);
    assert_handoff_exports(cx, handle);
    cx.update_window(handle, |_, window, _| {
        // The one difference is presentation: a manually installed plugin
        // always shows its band with its identity and Unload.
        assert!(visible(
            window,
            &format!("proofread-plugin-view/{GITHUB_ID}")
        ));
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

// ---------------------------------------------------------------------------
// Core wording names the provider that supplied the review
// ---------------------------------------------------------------------------

const RETITLED_PROVIDER: &str = "Acme Forge";
const PUSHED_HEAD: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

/// The bundled provider under another title, so every operation is available
/// and the only thing that differs is the name the reviewer reads.
fn retitled_github(api: String) -> Environment {
    Environment::new(api).with_bundled_changed(|bundled| {
        rewrite_script(
            &bundled.join("github"),
            "const PROVIDER_TITLE = \"GitHub\";",
            &format!("const PROVIDER_TITLE = \"{RETITLED_PROVIDER}\";"),
        );
    })
}

#[gpui_kit::test]
fn a_review_from_another_provider_is_described_with_that_providers_title(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let environment = retitled_github(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, "github");
    open_pull_request(cx, handle);

    // Finish review names the provider by the title it declares, never GitHub.
    write_line(cx, handle, FINDING);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| visible(window, "proofread-finish"));
    cx.update_window(handle, |_, window, _| {
        let account = label_of(window, "proofread-finish-account").expect("the account line");
        assert!(account.contains(RETITLED_PROVIDER), "{account}");
        assert!(!account.contains("GitHub"), "{account}");
        let send = window
            .find("proofread-finish-send")
            .label()
            .unwrap()
            .to_owned();
        assert!(
            send.contains(RETITLED_PROVIDER) || !send.contains("GitHub"),
            "{send}"
        );
    })
    .unwrap();
    press(cx, handle, "escape");

    // The revision notice after a push.
    let mut pushed = pull_request();
    pushed.head_sha = PUSHED_HEAD;
    github.advance(pushed);
    support::run_command_via(cx, handle, "Check for a newer revision");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-revision-notice").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let notice = label_of(window, "proofread-revision-notice").unwrap();
        assert_eq!(
            notice,
            format!(
                "{RETITLED_PROVIDER} has a newer head: {} → {}",
                &HEAD_SHA[..7],
                &PUSHED_HEAD[..7]
            )
        );
    })
    .unwrap();

    // The publication history, a section of the Finish review panel, where
    // nothing has been sent yet.
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-history-note").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let note = label_of(window, "proofread-finish-history-note").unwrap();
        assert!(
            note.contains(&format!("nothing here changes {RETITLED_PROVIDER}")),
            "{note}"
        );
    })
    .unwrap();
    press(cx, handle, "escape");

    // Finish review.
    press(cx, handle, "s");
    settle_until(cx, handle, |window| visible(window, "proofread-finish"));
    cx.update_window(handle, |_, window, _| {
        let words = labels_of(window, gpui_kit::Role::Label).join("\n");
        assert!(words.contains(RETITLED_PROVIDER), "{words}");
        assert!(!words.contains("GitHub"), "{words}");
        assert_eq!(
            window
                .find("proofread-finish-destination/github")
                .label()
                .map(|label| label.contains(RETITLED_PROVIDER)),
            Some(true),
            "the destination is named as the provider names itself"
        );
    })
    .unwrap();
}
