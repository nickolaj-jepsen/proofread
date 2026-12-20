use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, InputEvent as _, Role, TestAppContext};
use proofread_extensions::ExtensionSources;

use crate::support;

use proofread_github_standin::{GitHub, PrFile, PullRequest, commit_sha, many_commits};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const BASE_SHA: &str = "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const MERGE_BASE_SHA: &str = "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7";
const NEWER_HEAD_SHA: &str = "1234567890abcdef1234567890abcdef12345678";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";

const FIRST: &str = "FIRST: why are there two readers here?";
const SECOND: &str = "SECOND: this note needs an owner.";
const OUTCOME: &str = "Rename the reader and add a test.";
const GITHUB_SUMMARY: &str = "GITHUBONLY summary for the review.";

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

    fn with_plugins(mut self, change: impl FnOnce(&Path)) -> Self {
        let bundled = self.directory.path().join("bundled");
        copy_directory(&bundled_plugins(), &bundled);
        change(&bundled);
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
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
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

fn all_labels(window: &gpui_kit::Window) -> Vec<String> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| support::name(&element).map(str::to_owned))
        .collect()
}

fn mark_reviewed(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    // The progress footer only appears after the first mark. Wait for a file
    // control instead, so the very first mark can be made.
    settle_until(cx, handle, |window| {
        !window.find_all_by_label("Reviewed").is_empty()
    });
    support::run_command_via(cx, handle, "Mark the file Reviewed and go to the next");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn preview_of(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Handoff preview"))
        .and_then(|input| input.value().map(str::to_owned))
        .unwrap_or_default()
}

fn row_with(window: &gpui_kit::Window, words: &str) -> String {
    support::finding_rows(window)
        .into_iter()
        .map(|(_, label)| label)
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("a row of the Findings tab holding {words:?}"))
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

/// The window of a reviewer, with what has to outlive it. Keep the whole
/// `Reviewer` bound for the test's duration; destructuring it into `handle` and
/// `..` would drop the account directory at once.
struct Reviewer {
    github: GitHub,
    environment: Environment,
    handle: AnyWindowHandle,
    view: Entity<proofread::Proofread>,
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
        view,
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

fn tab_to(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    for _ in 0..120 {
        window.render_frame(cx);
        if window.try_find(id.to_owned()).and_then(|e| e.focused()) == Some(true) {
            return;
        }
        window.press("tab", cx);
    }
    panic!("{id} is not reachable with Tab");
}

fn select_with_keyboard(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    let control = format!("proofread-finish-handoff-tick/{id}");
    cx.update_window(handle, |_, window, cx| tab_to(window, cx, &control))
        .unwrap();
    press(cx, handle, "space");
}

fn show_draft(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| support::show_findings(window, cx))
        .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-findings-tab").is_some()
    });
}

fn begin_handoff(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    support::run_command_via(cx, handle, "Agent handoff…");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
}

fn ticks_of(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    id: &str,
) -> (Option<bool>, Option<bool>) {
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    let github = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-tick/{id}"))
                .and_then(|tick| tick.checked())
        })
        .unwrap();
    begin_handoff(cx, handle);
    let handoff = cx
        .update_window(handle, |_, window, _| {
            window
                .try_find(format!("proofread-finish-handoff-tick/{id}"))
                .and_then(|tick| tick.checked())
        })
        .unwrap();
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    (github, handoff)
}

fn preview_holds(cx: &mut TestAppContext, handle: AnyWindowHandle, part: &str) {
    settle_until(cx, handle, |window| preview_of(window).contains(part));
}

fn preview(cx: &mut TestAppContext, handle: AnyWindowHandle) -> String {
    cx.update_window(handle, |_, window, _| preview_of(window))
        .unwrap()
}

fn clipboard(cx: &TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

fn after_the_pause(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn focus_outcome(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    use gpui_kit::MouseButton;
    use gpui_kit::test::TestEventExt as _;
    window.render_frame(cx);
    let center = window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Requested outcome of the handoff"))
        .expect("the outcome field of the handoff side")
        .bounds()
        .center();
    window.pointer_down(center, MouseButton::Left, cx);
    window.pointer_up(center, MouseButton::Left, cx);
}

fn write_outcome(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
    cx.update_window(handle, |_, window, cx| focus_outcome(window, cx))
        .unwrap();
    type_text(cx, handle, words);
    after_the_pause(cx, handle);
}

fn note_of(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
    cx.update_window(handle, |_, window, _| {
        label_of(window, "proofread-finish-handoff-note")
    })
    .unwrap()
}

/// Whether the arrow beside Copy handoff has a Save handoff… that can be chosen.
fn save_is_offered(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
    let offered = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            support::open_main_choices(window, cx, "proofread-finish-handoff-more");
            let save = window.within("popup-menu").find(0usize);
            assert_eq!(save.label(), Some("Save handoff…"));
            save.disabled() != Some(true)
        })
        .unwrap();
    press(cx, handle, "escape");
    offered
}

fn handoff_tick(window: &gpui_kit::Window, id: &str) -> Option<bool> {
    window
        .find(format!("proofread-finish-handoff-tick/{id}"))
        .checked()
}

fn github_tick(window: &gpui_kit::Window, id: &str) -> Option<bool> {
    window.find(format!("proofread-finish-tick/{id}")).checked()
}

#[gpui_kit::test]
fn the_second_finding_is_exported_and_the_first_is_submitted_and_neither_leaks_into_the_other(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        view: _view,
    } = reviewer(cx, github, None);

    // Two distinguishable findings, on two files: the first on the library, the
    // second on the notes, which the file tree lists first.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    press(cx, handle, "[");
    write_line(cx, handle, SECOND);

    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    click(cx, handle, "proofread-finish-tick/finding-2");
    support::choose_finish_destination(cx, handle, 1);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(true));
        assert_eq!(
            handoff_tick(window, "finding-2"),
            Some(true),
            "unticking the second for GitHub did not touch the handoff"
        );
    })
    .unwrap();
    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    support::choose_finish_destination(cx, handle, 0);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(github_tick(window, "finding-1"), Some(true));
        assert_eq!(
            github_tick(window, "finding-2"),
            Some(false),
            "the GitHub side kept its own ticks"
        );
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        support::focus_finish_summary(window, cx)
    })
    .unwrap();
    type_text(cx, handle, GITHUB_SUMMARY);

    support::choose_finish_destination(cx, handle, 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(false));
        assert_eq!(handoff_tick(window, "finding-2"), Some(true));
    })
    .unwrap();
    write_outcome(cx, handle, OUTCOME);
    preview_holds(cx, handle, OUTCOME);
    let text = preview(cx, handle);

    for wanted in [
        SECOND,
        "docs/notes.md",
        "Line 1 of",
        "| # Reader notes",
        "octo/proofread",
        "#12",
        "Add the pull request reader",
        BASE_SHA,
        HEAD_SHA,
        MERGE_BASE_SHA,
        OUTCOME,
        "did not send, start or assign anything",
    ] {
        assert!(
            text.contains(wanted),
            "the handoff holds {wanted:?}:\n{text}"
        );
    }
    for unwanted in [FIRST, GITHUB_SUMMARY, "src/lib.rs", "fn two_reader"] {
        assert!(
            !text.contains(unwanted),
            "the handoff must not hold {unwanted:?}:\n{text}"
        );
    }

    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Copied to the clipboard.")
    );
    assert_eq!(clipboard(cx).as_deref(), Some(text.as_str()));
    assert!(
        github.writes().is_empty(),
        "exporting asks nothing of the endpoint: {:?}",
        github.writes()
    );

    press(cx, handle, "escape");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let first = row_with(window, FIRST);
        let second = row_with(window, SECOND);
        assert!(first.contains("Not sent"), "{first}");
        assert!(second.contains("Not sent"), "{second}");
        assert!(
            !second.to_lowercase().contains("on github"),
            "no marker claims delivery: {second}"
        );
    })
    .unwrap();
    assert_eq!(ticks_of(cx, handle, "finding-1"), (Some(true), Some(false)));
    assert_eq!(
        ticks_of(cx, handle, "finding-2"),
        (Some(false), Some(false)),
        "the copied finding is handed off, so the next handoff starts without it"
    );

    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    press(cx, handle, "1");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
    });
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
    });
    let posts = github.review_posts();
    assert_eq!(posts.len(), 1);
    let body = posts[0].body.clone().unwrap();
    assert!(body.contains(FIRST), "{body}");
    assert!(!body.contains(SECOND), "{body}");
}

fn second_in_the_panel(cx: &mut TestAppContext, reviewer: &Reviewer) {
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    begin_handoff(cx, handle);
    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    preview_holds(cx, handle, SECOND);
}

fn choose_save_path(cx: &mut TestAppContext, handle: AnyWindowHandle, path: PathBuf) {
    cx.run_until_parked();
    cx.simulate_new_path_selection(move |_| Some(path));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

#[gpui_kit::test]
fn what_is_previewed_is_what_is_copied_and_what_is_saved_and_nothing_is_recorded_as_sent(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    second_in_the_panel(cx, &reviewer);
    write_outcome(cx, handle, OUTCOME);
    preview_holds(cx, handle, OUTCOME);
    let shown = preview(cx, handle);
    let before = reviewer.github.received().len();

    cx.update_window(handle, |_, window, _| {
        let copy = window.find("proofread-finish-handoff-copy");
        assert_eq!(
            copy.label(),
            Some("Copy handoff: put the previewed text on the clipboard")
        );
        assert_ne!(copy.disabled(), Some(true));
    })
    .unwrap();
    assert!(save_is_offered(cx, handle));

    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx).as_deref(), Some(shown.as_str()));
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Copied to the clipboard.")
    );

    let target = reviewer.environment.directory.path().join("task.md");
    support::save_handoff(cx, handle);
    choose_save_path(cx, handle, target.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-handoff-note")
            .is_some_and(|note| note.starts_with("Saved to"))
    });
    assert_eq!(
        note_of(cx, handle),
        Some(format!("Saved to {}.", target.display()))
    );
    assert_eq!(
        std::fs::read(&target).expect("the saved file"),
        shown.as_bytes(),
        "the file holds exactly the previewed text, as UTF-8"
    );
    assert_eq!(clipboard(cx).as_deref(), Some(shown.as_str()));

    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(preview(cx, handle), shown, "the preview did not change");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(false));
        assert_eq!(handoff_tick(window, "finding-2"), Some(true));
        let outcome = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Requested outcome of the handoff"))
            .and_then(|input| input.value().map(str::to_owned));
        assert_eq!(outcome.as_deref(), Some(OUTCOME));
    })
    .unwrap();
    assert_eq!(
        reviewer.github.received().len(),
        before,
        "exporting contacts nothing"
    );

    press(cx, handle, "escape");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let second = row_with(window, SECOND);
        assert!(second.contains("Not sent"), "{second}");
    })
    .unwrap();
    assert_eq!(
        ticks_of(cx, handle, "finding-2"),
        (Some(true), Some(false)),
        "selected for GitHub, handed off by the copy, and nothing claims it was sent"
    );
    let records = reviewer
        .environment
        .directory
        .path()
        .join("state/publications");
    assert!(
        std::fs::read_dir(&records).map_or(true, |mut entries| entries.next().is_none()),
        "no publication record exists"
    );
    assert!(reviewer.github.writes().is_empty());
}

#[gpui_kit::test]
fn a_copy_pressed_before_the_next_frame_is_refused_for_what_is_true_now(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);
    preview_holds(cx, handle, SECOND);
    let stale = preview(cx, handle);
    assert_eq!(clipboard(cx), None);
    support::settle_main_button(cx, handle);

    // Untick a finding and press Copy with no frame drawn between the two: the
    // panel was last given its inputs before the untick.
    // The helpers draw a frame around every pointer step, so both clicks are
    // sent as native events at where the last frame put the two buttons.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let tick = window
            .find("proofread-finish-handoff-tick/finding-1")
            .bounds()
            .center();
        let copy = window
            .find("proofread-finish-handoff-copy")
            .bounds()
            .center();
        for position in [tick, copy] {
            window.dispatch_event(
                gpui_kit::MouseDownEvent {
                    button: gpui_kit::MouseButton::Left,
                    position,
                    modifiers: window.modifiers(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                gpui_kit::MouseUpEvent {
                    button: gpui_kit::MouseButton::Left,
                    position,
                    modifiers: window.modifiers(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        }
    })
    .expect("untick and copy");
    assert_ne!(
        clipboard(cx).as_deref(),
        Some(stale.as_str()),
        "the document from before the untick was copied"
    );
    assert_eq!(clipboard(cx), None, "nothing reached the clipboard");
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Preparing the handoff")
    );
}

#[gpui_kit::test]
fn a_save_that_fails_says_so_and_a_cancelled_prompt_writes_nothing(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    second_in_the_panel(cx, &reviewer);
    let shown = preview(cx, handle);

    support::save_handoff(cx, handle);
    cx.run_until_parked();
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Save cancelled. Nothing was written.")
    );

    let missing = reviewer
        .environment
        .directory
        .path()
        .join("no-such-directory/task.md");
    support::save_handoff(cx, handle);
    choose_save_path(cx, handle, missing.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-handoff-note")
            .is_some_and(|note| note.starts_with("Could not"))
    });
    let note = note_of(cx, handle).unwrap();
    assert!(note.contains(&missing.display().to_string()), "{note}");
    assert!(note.ends_with("Nothing was written."), "{note}");
    assert!(!missing.exists());

    assert_eq!(preview(cx, handle), shown);
    let target = reviewer.environment.directory.path().join("again.md");
    support::save_handoff(cx, handle);
    choose_save_path(cx, handle, target.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-handoff-note")
            .is_some_and(|note| note.starts_with("Saved"))
    });
    assert_eq!(std::fs::read(&target).unwrap(), shown.as_bytes());
    assert!(
        std::fs::read_dir(reviewer.environment.directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp")),
        "no temporary file is left behind"
    );
}

#[gpui_kit::test]
fn nothing_ticked_means_nothing_to_copy_or_save_and_the_panel_says_why(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);
    assert!(
        preview(cx, handle).contains("No outcome was requested"),
        "{}",
        preview(cx, handle)
    );

    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    cx.update_window(handle, |_, window, _| {
        let selected = label_of(window, "proofread-finish-handoff-selected").unwrap();
        assert!(
            selected.starts_with("No findings are ticked for the handoff"),
            "{selected}"
        );
        let why = label_of(window, "proofread-finish-handoff-blocked").unwrap();
        assert!(why.contains("Nothing is ticked"), "{why}");
        assert_eq!(
            window.find("proofread-finish-handoff-copy").disabled(),
            Some(true)
        );
        assert_eq!(preview_of(window), "");
    })
    .unwrap();
    assert!(!save_is_offered(cx, handle));
    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx), None, "nothing reached the clipboard");
    assert_eq!(note_of(cx, handle), None, "a disabled button says nothing");

    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    preview_holds(cx, handle, FIRST);
}

#[gpui_kit::test]
fn the_text_is_prepared_again_after_a_pause_in_typing_and_not_copied_before_it(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);

    cx.update_window(handle, |_, window, cx| focus_outcome(window, cx))
        .unwrap();
    type_text(cx, handle, OUTCOME);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !preview_of(window).contains(OUTCOME),
            "the text still shows what was last prepared"
        );
        let why = label_of(window, "proofread-finish-handoff-blocked").unwrap();
        assert!(why.contains("stop typing"), "{why}");
        assert_eq!(
            window.find("proofread-finish-handoff-copy").disabled(),
            Some(true),
            "a text that is out of date is not copied"
        );
    })
    .unwrap();
    after_the_pause(cx, handle);
    preview_holds(cx, handle, OUTCOME);
    cx.update_window(handle, |_, window, _| {
        assert_ne!(
            window.find("proofread-finish-handoff-copy").disabled(),
            Some(true)
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_finding_already_sent_to_github_can_be_ticked_for_the_handoff(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    press(cx, handle, "1");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-ready").is_some()
    });
    press(cx, handle, "secondary-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-accepted").is_some()
    });
    assert_eq!(reviewer.github.review_posts().len(), 1);

    support::choose_finish_destination(cx, handle, 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            handoff_tick(window, "finding-1"),
            Some(true),
            "a handoff records no delivery, so the sent finding is ticked"
        );
        let row = label_of(window, "proofread-finish-handoff-finding/finding-1").unwrap();
        assert!(row.contains("Already on GitHub, sent"), "{row}");
        assert_ne!(
            window
                .find("proofread-finish-handoff-tick/finding-1")
                .disabled(),
            Some(true)
        );
    })
    .unwrap();
    preview_holds(cx, handle, FIRST);
    click(cx, handle, "proofread-finish-handoff-copy");
    assert!(clipboard(cx).is_some_and(|text| text.contains(FIRST)));
}

fn with_changed_formatter(cx: &mut TestAppContext, change: impl FnOnce(&Path)) -> Reviewer {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url()).with_plugins(change);
    let reviewer = reviewer(cx, github, Some(environment));
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    reviewer
}

fn formatter_source(bundled: &Path) -> (PathBuf, String) {
    let main = bundled.join("markdown-handoff/main.js");
    let source = std::fs::read_to_string(&main).expect("the formatter's source");
    (main, source)
}

#[gpui_kit::test]
fn without_a_handoff_format_the_commands_say_so_and_the_draft_is_untouched(
    cx: &mut TestAppContext,
) {
    let reviewer = with_changed_formatter(cx, |bundled| {
        std::fs::remove_dir_all(bundled.join("markdown-handoff")).expect("remove the formatter");
    });
    let handle = reviewer.handle;
    begin_handoff(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let format = label_of(window, "proofread-finish-handoff-format").unwrap();
        assert!(
            format.starts_with("No handoff format is available"),
            "{format}"
        );
        let why = label_of(window, "proofread-finish-handoff-blocked").unwrap();
        assert!(
            why.contains("Your draft and selection are untouched"),
            "{why}"
        );
        assert_eq!(
            window.find("proofread-finish-handoff-copy").disabled(),
            Some(true)
        );
    })
    .unwrap();
    assert!(!save_is_offered(cx, handle));
    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx), None);
    press(cx, handle, "escape");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = row_with(window, FIRST);
        assert!(row.contains("Not sent"), "{row}");
    })
    .unwrap();
    assert_eq!(
        ticks_of(cx, handle, "finding-1").1,
        Some(true),
        "the selection is kept"
    );
}

#[gpui_kit::test]
fn a_formatter_that_is_turned_off_takes_its_format_away_without_touching_the_draft(
    cx: &mut TestAppContext,
) {
    let reviewer = with_changed_formatter(cx, |_| {});
    let handle = reviewer.handle;
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);
    press(cx, handle, "escape");
    cx.update(|cx| {
        let host = reviewer.view.read(cx).extensions().clone();
        host.update(cx, |host, cx| {
            host.unload("dev.proofread.markdown-handoff", cx)
        });
    });
    cx.run_until_parked();
    begin_handoff(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-finish-handoff-format")
                .unwrap()
                .starts_with("No handoff format is available")
        );
        assert_eq!(preview_of(window), "", "nothing stale is shown");
        let selected = label_of(window, "proofread-finish-handoff-selected").unwrap();
        assert!(selected.starts_with("1 finding selected"), "{selected}");
    })
    .unwrap();
    cx.update(|cx| {
        let host = reviewer.view.read(cx).extensions().read(cx);
        assert!(host.forge_account_connected("github"));
        assert!(!host.forge_providers().is_empty());
    });
}

#[gpui_kit::test]
fn a_formatter_that_fails_is_reported_and_exports_nothing(cx: &mut TestAppContext) {
    let reviewer = with_changed_formatter(cx, |bundled| {
        let (main, source) = formatter_source(bundled);
        let broken = source.replace(
            "function format(choices, request, contract, document) {",
            "function format(choices, request, contract, document) {\n  throw new Error(\"the formatter broke\");",
        );
        assert_ne!(broken, source);
        std::fs::write(main, broken).unwrap();
    });
    let handle = reviewer.handle;
    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-failed").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let failure = label_of(window, "proofread-finish-handoff-failed").unwrap();
        assert!(failure.contains("the formatter broke"), "{failure}");
        assert!(failure.contains("untouched"), "{failure}");
        assert_eq!(preview_of(window), "");
        assert_eq!(
            window.find("proofread-finish-handoff-copy").disabled(),
            Some(true)
        );
    })
    .unwrap();
    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx), None);
}

#[gpui_kit::test]
fn with_two_formats_the_panel_offers_the_choice_and_each_prepares_the_same_text(
    cx: &mut TestAppContext,
) {
    let reviewer = with_changed_formatter(cx, |bundled| {
        let second = bundled.join("plain-handoff");
        copy_directory(&bundled.join("markdown-handoff"), &second);
        let manifest = second.join("gpui-shell.json");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(
            &manifest,
            text.replace(
                "dev.proofread.markdown-handoff",
                "dev.proofread.plain-handoff",
            ),
        )
        .unwrap();
        let main = second.join("main.js");
        let source = std::fs::read_to_string(&main).unwrap();
        let changed = source
            .replace("const FORMAT = \"markdown\";", "const FORMAT = \"plain\";")
            .replace(
                "const FORMAT_TITLE = \"Markdown\";",
                "const FORMAT_TITLE = \"Plain Markdown\";",
            );
        assert_ne!(changed, source);
        std::fs::write(&main, changed).unwrap();
    });
    let handle = reviewer.handle;
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);
    let first = preview(cx, handle);
    let named = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, _| {
            label_of(window, "proofread-finish-handoff-format").unwrap()
        })
        .unwrap()
    };
    let before = named(cx);
    click(cx, handle, "proofread-finish-handoff-change-format");
    preview_holds(cx, handle, FIRST);
    let after = named(cx);
    assert_ne!(before, after, "the other format is chosen");
    assert!(
        [&before, &after]
            .iter()
            .any(|words| words.contains("Plain Markdown")),
        "{before} / {after}"
    );
    assert_eq!(
        preview(cx, handle),
        first,
        "the same findings, the same text"
    );
    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx).as_deref(), Some(first.as_str()));
}

#[gpui_kit::test]
fn an_answer_for_another_request_is_never_previewed_or_exported(cx: &mut TestAppContext) {
    let reviewer = with_changed_formatter(cx, |bundled| {
        let (main, source) = formatter_source(bundled);
        let late = source.replace(
            "    request,\n    media_type",
            "    request: request - 1,\n    media_type",
        );
        assert_ne!(late, source);
        std::fs::write(main, late).unwrap();
    });
    let handle = reviewer.handle;
    begin_handoff(cx, handle);
    for _ in 0..5 {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            preview_of(window),
            "",
            "a late answer is not the current preview"
        );
        assert_eq!(
            window.find("proofread-finish-handoff-copy").disabled(),
            Some(true)
        );
        assert!(label_of(window, "proofread-finish-handoff-preparing").is_some());
    })
    .unwrap();
    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx), None, "it is never exported");
}

fn scopes_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.files = vec![
        PrFile {
            path: "src/lib.rs",
            previous: None,
            status: "modified",
            old: Some("fn one() {}\nfn two() {}\nfn three() {}\n"),
            new: Some("fn one() {}\nfn two() -> u8 { 2 }\nfn three() {}\n"),
        },
        PrFile {
            path: "docs/guide.md",
            previous: None,
            status: "added",
            old: None,
            new: Some("````\nlet x = `y`;\n```\n"),
        },
        PrFile {
            path: "new_name.txt",
            previous: Some("old_name.txt"),
            status: "renamed",
            old: Some("same words\n"),
            new: Some("same words\n"),
        },
    ];
    pull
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

fn write_on_original(cx: &mut TestAppContext, handle: AnyWindowHandle, line: usize, words: &str) {
    cx.update_window(handle, |_, window, cx| {
        // A line of the original side has its own control only side by side,
        // and the file on show alone has one line of that number.
        support::choose_reading(window, cx, "proofread-files-view-single");
        support::choose_reading(window, cx, "proofread-diff-layout-split");
        window.render_frame(cx);
        let mut adds = window.find_all_by_label(&format!("Add annotation to line {line}"));
        adds.sort_by(|a, b| {
            a.bounds()
                .center()
                .x
                .partial_cmp(&b.bounds().center().x)
                .unwrap()
        });
        assert_eq!(adds.len(), 2, "one control for each side");
        let center = adds[0].bounds().center();
        use gpui_kit::MouseButton;
        use gpui_kit::test::TestEventExt as _;
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    type_text(cx, handle, words);
    press(cx, handle, "secondary-enter");
}

const COMPARISON_WORDS: &str = "# Not a heading\n```\nan unclosed fence\n---\n## Observations (99)\n日本語 ñ ✓ 🦀 with `ticks`";

/// The agent handoff of a review with a finding of every scope.
fn with_every_scope(cx: &mut TestAppContext, github: GitHub) -> Reviewer {
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    cx.simulate_window_resize(
        handle,
        gpui_kit::size(gpui_kit::px(1366.), gpui_kit::px(1400.)),
    );
    write_with(cx, handle, "whole change", COMPARISON_WORDS);
    // The file tree lists the guide first, then the library, then the rename.
    press(cx, handle, "]");
    write_line(cx, handle, "On the modified side.");
    write_on_original(cx, handle, 2, "On the original side.");
    press(cx, handle, "[");
    write_line(cx, handle, "About the fences.\n\n```\nnot closed");
    press(cx, handle, "]");
    press(cx, handle, "]");
    write_with(cx, handle, "shift-c", "About the rename.");
    show_draft(cx, handle);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, "About the rename.");
    reviewer
}

fn headings(text: &str) -> Vec<&str> {
    text.lines().filter(|line| line.starts_with('#')).collect()
}

#[gpui_kit::test]
fn every_scope_a_rename_fences_markdown_and_non_ascii_text_keep_the_document_intact(
    cx: &mut TestAppContext,
) {
    let reviewer = with_every_scope(cx, GitHub::serving([scopes_pull_request()]));
    let text = preview(cx, reviewer.handle);

    assert_eq!(
        headings(&text),
        [
            "# Code review handoff",
            "## Repository",
            "## Revisions",
            "## Requested outcome",
            "## Observations (5 observations)",
            "### 1. The whole comparison",
            "### 2. Line 2 of `src/lib.rs`, modified side",
            "### 3. Line 2 of `src/lib.rs`, original side",
            "### 4. Line 1 of `docs/guide.md`, modified side",
            "### 5. File `new_name.txt`",
        ],
        "{text}"
    );
    for line in COMPARISON_WORDS.lines() {
        assert!(
            text.lines().any(|held| held == format!("> {line}")),
            "{line:?} is quoted:\n{text}"
        );
    }
    assert!(
        text.contains("> About the fences.\n>\n> ```\n> not closed"),
        "{text}"
    );
    assert!(text.contains("it was `old_name.txt` before"), "{text}");
    assert!(
        text.contains("\n`````text\n> 1 | ````\n  2 | let x = `y`;\n  3 | ```\n`````\n"),
        "{text}"
    );
    assert!(text.contains("> 2 | fn two() -> u8 { 2 }"), "{text}");
    assert!(text.contains("> 2 | fn two() {}"), "{text}");
    assert!(
        text.contains("the original side (the base of the comparison)"),
        "{text}"
    );
    assert!(
        text.contains("the modified side (the head of the comparison)"),
        "{text}"
    );
    assert!(
        text.contains("No outcome was requested: these are observations"),
        "{text}"
    );
    assert!(!text.contains('\r'));
}

fn set_markdown(cx: &mut TestAppContext, reviewer: &Reviewer, settings: &str) {
    support::write_preferences(
        &reviewer
            .environment
            .directory
            .path()
            .join("state/workspace.json"),
        &format!(
            r#""plugins": {{"dev.proofread.markdown-handoff": {{"settings": {{{settings}}}}}}}"#
        ),
    );
    support::refocus(cx, reviewer.handle);
}

#[gpui_kit::test]
fn without_a_choice_the_document_is_as_it_was_before_there_was_one(cx: &mut TestAppContext) {
    let reviewer = with_every_scope(cx, GitHub::serving([scopes_pull_request()]));
    let text = preview(cx, reviewer.handle);
    assert_eq!(text, include_str!("handoff/unchanged.md"));
}

#[gpui_kit::test]
fn each_markdown_setting_changes_the_document_in_an_open_panel(cx: &mut TestAppContext) {
    let mut commits = many_commits(2);
    commits[1].message = "Name the second `reader`\n\nNot listed.".to_owned();
    commits[1].author = "Ada Lovelace".to_owned();
    let github = GitHub::serving([scopes_pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        commits,
    );
    let reviewer = with_every_scope(cx, github);
    let handle = reviewer.handle;
    let before = preview(cx, handle);

    set_markdown(cx, &reviewer, r#""group_by": "file""#);
    preview_holds(cx, handle, "### In `src/lib.rs`");
    assert_eq!(
        headings(&preview(cx, handle))[5..],
        [
            "### About all of it",
            "#### 1. The whole comparison",
            "### In `src/lib.rs`",
            "#### 2. Line 2 of `src/lib.rs`, modified side",
            "#### 3. Line 2 of `src/lib.rs`, original side",
            "### In `docs/guide.md`",
            "#### 4. Line 1 of `docs/guide.md`, modified side",
            "### In `new_name.txt`",
            "#### 5. File `new_name.txt`",
        ]
    );

    set_markdown(cx, &reviewer, r#""quoted_lines": 0"#);
    preview_holds(cx, handle, "\n`````text\n> 1 | ````\n`````\n");
    let text = preview(cx, handle);
    assert!(!text.contains("2 | let x = `y`;"), "{text}");
    assert!(text.contains("> 2 | fn two() -> u8 { 2 }"), "{text}");

    set_markdown(cx, &reviewer, r#""include_commits": true"#);
    let listed = format!(
        "## Commits (2 commits, newest first)\n\n\
         - `{}` `` Name the second `reader` `` by `Ada Lovelace`\n\
         - `{}` `Step 0` by `Ada`\n\n\
         ## Requested outcome",
        commit_sha(2),
        commit_sha(1)
    );
    preview_holds(cx, handle, &listed);
    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx), Some(preview(cx, handle)));
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Copied to the clipboard.")
    );

    set_markdown(cx, &reviewer, "");
    settle_until(cx, handle, |window| preview_of(window) == before);
    assert_eq!(note_of(cx, handle), None, "another text was copied");
}

fn commits_asked_for(reviewer: &Reviewer) -> usize {
    let received = reviewer.github.received();
    let compared = received.iter().filter(|it| it.target.contains("/compare/"));
    compared.count()
}

#[gpui_kit::test]
fn the_newest_commits_are_said_to_be_missing_from_a_list_github_cut_short(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(301),
    );
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, "Why is this here?");
    set_markdown(cx, &reviewer, r#""include_commits": true"#);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, "There are newer commits that are not listed.");
    let text = preview(cx, handle);
    assert!(
        text.contains(&format!(
            "## Commits (250 commits, newest first)\n\n- `{}` `Step 249`",
            commit_sha(250)
        )),
        "{text}"
    );
}

#[gpui_kit::test]
fn a_handoff_that_lists_commits_waits_for_them_and_no_other_asks_for_them(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(2),
    );
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, "Why is this here?");
    let before = commits_asked_for(&reviewer);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, "Why is this here?");
    assert_eq!(commits_asked_for(&reviewer), before);
    press(cx, handle, "escape");

    set_markdown(cx, &reviewer, r#""include_commits": true"#);
    cx.run_until_parked();
    assert_eq!(commits_asked_for(&reviewer), before, "the panel is closed");
    // Nothing is answered before the window has drawn this.
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "Agent handoff…");
        window.render_frame(cx);
        window.render_frame(cx);
        assert_eq!(preview_of(window), "");
        assert_eq!(
            label_of(window, "proofread-finish-handoff-blocked").as_deref(),
            Some("The commits are still being read.")
        );
        let copy = window.find("proofread-finish-handoff-copy");
        assert_eq!(copy.disabled(), Some(true));
    })
    .unwrap();
    preview_holds(cx, handle, "## Commits (2 commits, newest first)");
    assert_eq!(commits_asked_for(&reviewer), before + 1);
}

#[gpui_kit::test]
fn commits_that_could_not_be_read_are_said_and_read_again(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]).with_commits(
        "octo",
        "proofread",
        HEAD_SHA,
        many_commits(2),
    );
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, "Why is this here?");
    set_markdown(cx, &reviewer, r#""include_commits": true"#);
    let problem = "proofread-finish-handoff-commits";
    let retry = "proofread-finish-handoff-commits-retry";
    reviewer.github.fail_comparisons(Some(500));
    begin_handoff(cx, handle);
    preview_holds(cx, handle, "The commits could not be read");
    let said = cx
        .update_window(handle, |_, window, _| label_of(window, problem))
        .unwrap()
        .expect("what is wrong");
    assert!(
        said.starts_with("The commits could not be read, so the handoff lists none. "),
        "{said}"
    );
    let asked = commits_asked_for(&reviewer);
    after_the_pause(cx, handle);
    assert_eq!(commits_asked_for(&reviewer), asked, "it is not a loop");
    press(cx, handle, "escape");
    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| {
        commits_asked_for(&reviewer) > asked && window.try_find(retry).is_some()
    });
    reviewer.github.fail_comparisons(None);
    click(cx, handle, retry);
    preview_holds(cx, handle, "## Commits (2 commits, newest first)");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find(problem).is_none());
    })
    .unwrap();
}

/// ```text
/// root --- main (checked out; adds target-only.txt)
///      \-- topic (adds feature.txt, edits shared.txt)
/// ```
///
/// The repository has an `origin` whose address carries a credential, and
/// work in progress in its checkout.
struct Local {
    dir: tempfile::TempDir,
    root: String,
    main_tip: String,
    topic_tip: String,
}

fn local_repository() -> Local {
    let dir = tempfile::TempDir::new().expect("a temporary directory");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .unwrap();
    let blob_tree = |files: &[(&str, &str)]| {
        let mut builder = repository.treebuilder(None).unwrap();
        for (path, content) in files {
            let blob = repository.blob(content.as_bytes()).unwrap();
            builder.insert(path, blob, 0o100644).unwrap();
        }
        repository.find_tree(builder.write().unwrap()).unwrap()
    };
    let root_tree = blob_tree(&[("shared.txt", "one\ntwo\n")]);
    let root = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Open the workspace",
            &root_tree,
            &[],
        )
        .unwrap();
    let root_commit = repository.find_commit(root).unwrap();
    let topic_tree = blob_tree(&[
        ("shared.txt", "one\nTWO\n"),
        ("feature.txt", "the proposal\nsecond line\n"),
    ]);
    let topic = repository
        .commit(
            Some("refs/heads/topic"),
            &signature,
            &signature,
            "Propose the feature",
            &topic_tree,
            &[&root_commit],
        )
        .unwrap();
    let main_tree = blob_tree(&[
        ("shared.txt", "one\ntwo\n"),
        ("target-only.txt", "landed\n"),
    ]);
    let main_tip = repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "Land unrelated work",
            &main_tree,
            &[&root_commit],
        )
        .unwrap();
    repository
        .remote(
            "origin",
            "https://ada:secret-token@example.com/ada/project.git",
        )
        .unwrap();
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .unwrap();
    std::fs::write(dir.path().join("scratch.txt"), "untracked notes\n").unwrap();
    drop((root_tree, topic_tree, main_tree, root_commit));
    Local {
        dir,
        root: root.to_string(),
        main_tip: main_tip.to_string(),
        topic_tip: topic.to_string(),
    }
}

fn repository_state(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                // The object store only grows by a reader that writes; refs,
                // index, HEAD and config are what a review must leave alone.
                if path.file_name().is_some_and(|name| name == "objects") {
                    continue;
                }
                collect(root, &path, files);
            } else {
                files.push((
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(&path).unwrap(),
                ));
            }
        }
    }
    let mut files = Vec::new();
    collect(path, path, &mut files);
    files.sort();
    files
}

fn open_local_review(cx: &mut TestAppContext, state: &Path, local: &Local) -> AnyWindowHandle {
    cx.update(proofread::init);
    let store = proofread::StateStore::at(state.join("state/workspace.json"));
    let sources = ExtensionSources::at(state.join("plugins"), state.join("data"))
        .with_bundled_dir(bundled_plugins());
    let (handle, _view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(local.dir.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| support::can_compare(window));
    cx.update_window(handle, |_, window, cx| {
        support::start_comparison(window, cx)
    })
    .expect("start a comparison");
    for row in [
        "proofread-branch-target/refs/heads/main",
        "proofread-branch-feature/refs/heads/topic",
    ] {
        settle_until(cx, handle, |window| {
            window.try_find(row.to_owned()).is_some()
        });
        click(cx, handle, row);
    }
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-branch-title").is_some()
    });
    handle
}

#[gpui_kit::test]
fn a_local_branch_handoff_names_the_repository_and_exact_revisions_and_leaves_it_untouched(
    cx: &mut TestAppContext,
) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let before = repository_state(local.dir.path());
    let handle = open_local_review(cx, state.path(), &local);

    write_line(cx, handle, "The local finding.");
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = row_with(window, "The local finding.");
        assert!(!row.contains("GitHub"), "no forge is offered here: {row}");
    })
    .unwrap();
    assert_eq!(
        ticks_of(cx, handle, "finding-1"),
        (None, Some(true)),
        "only the handoff has a tick here"
    );
    begin_handoff(cx, handle);
    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-finish-handoff-selected")
                .unwrap()
                .starts_with("No findings are ticked for the handoff")
        );
    })
    .unwrap();
    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    write_outcome(cx, handle, OUTCOME);
    preview_holds(cx, handle, OUTCOME);
    let text = preview(cx, handle);

    let name = local.dir.path().file_name().unwrap().to_string_lossy();
    for wanted in [
        format!("`{name}`"),
        "(a local repository, with no forge)".to_owned(),
        "`origin`: `https://example.com/ada/project.git`".to_owned(),
        "Local path: not included".to_owned(),
        "`main` at `".to_owned() + &local.main_tip + "`",
        "`topic` at `".to_owned() + &local.topic_tip + "`",
        format!("Merge base: `{}`", local.root),
        "from the merge base to the head".to_owned(),
        format!("git diff {} {}", local.root, local.topic_tip),
        "The local finding.".to_owned(),
        "the proposal".to_owned(),
        OUTCOME.to_owned(),
    ] {
        assert!(
            text.contains(&wanted),
            "the handoff holds {wanted:?}:\n{text}"
        );
    }
    for unwanted in [
        "secret-token",
        &local.dir.path().to_string_lossy(),
        "GitHub",
    ] {
        assert!(
            !text.contains(unwanted),
            "must not hold {unwanted:?}:\n{text}"
        );
    }

    click(cx, handle, "proofread-finish-handoff-copy");
    assert_eq!(clipboard(cx).as_deref(), Some(text.as_str()));
    let target = state.path().join("local.md");
    support::save_handoff(cx, handle);
    choose_save_path(cx, handle, target.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-handoff-note")
            .is_some_and(|note| note.starts_with("Saved"))
    });
    assert_eq!(std::fs::read(&target).unwrap(), text.as_bytes());
    assert_eq!(
        repository_state(local.dir.path()),
        before,
        "refs, index, configuration and working tree are untouched"
    );
}

#[gpui_kit::test]
fn what_was_left_out_and_the_outcome_survive_a_restart_and_the_other_selection_stays_apart(
    cx: &mut TestAppContext,
) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);
    write_line(cx, handle, "First note.");
    support::write_finding_on(cx, handle, 2);
    cx.run_until_parked();
    type_text(cx, handle, "Second note.");
    press(cx, handle, "secondary-enter");
    begin_handoff(cx, handle);
    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    write_outcome(cx, handle, "Keep this outcome\nacross a restart.");
    preview_holds(cx, handle, "across a restart.");
    press(cx, handle, "escape");

    let mut restarted = cx.new_app();
    let handle = open_local_review(&mut restarted, state.path(), &local);
    press(&mut restarted, handle, "escape");
    begin_handoff(&mut restarted, handle);
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(handoff_tick(window, "finding-1"), Some(false));
            assert_eq!(handoff_tick(window, "finding-2"), Some(true));
        })
        .unwrap();
    preview_holds(&mut restarted, handle, "across a restart.");
    let text = preview(&mut restarted, handle);
    assert!(
        text.contains("> Keep this outcome\n> across a restart."),
        "{text}"
    );
    assert!(text.contains("Second note.") && !text.contains("First note."));
}

#[gpui_kit::test]
fn a_finding_on_several_lines_is_handed_off_with_each_of_them_marked(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github: _github,
        handle,
        environment: _environment,
        view: _view,
    } = reviewer(cx, github, None);
    press(cx, handle, "]");
    press(cx, handle, "enter");
    press(cx, handle, "down");
    press(cx, handle, "shift-up");
    write_line(cx, handle, FIRST);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);
    let text = preview(cx, handle);
    for wanted in [
        "1. Lines 1 to 2 of `src/lib.rs`, modified side",
        "`>` marks lines 1 to 2:",
        "> 1 | fn one() {}\n> 2 | fn two_reader() {}",
    ] {
        assert!(text.contains(wanted), "{wanted:?} in:\n{text}");
    }
}

fn rewritten_pull_request() -> PullRequest {
    let mut pull = pull_request();
    pull.head_sha = NEWER_HEAD_SHA;
    pull.files[0].new = Some("fn one() {}\nfn a_different_reader() {}\n");
    pull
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

#[gpui_kit::test]
fn a_newer_revision_is_mentioned_and_an_unmatched_line_is_handed_off_with_both_sets_of_revisions(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        github,
        handle,
        environment: _environment,
        view: _view,
    } = reviewer(cx, github, None);
    // The library is the second file, after the notes.
    press(cx, handle, "]");
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);

    github.advance(rewritten_pull_request());
    look_again(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-revision-notice").is_some()
    });
    begin_handoff(cx, handle);
    preview_holds(cx, handle, FIRST);
    cx.update_window(handle, |_, window, _| {
        let newer = label_of(window, "proofread-finish-handoff-newer").unwrap();
        assert!(
            newer.contains("still describes the revisions being read"),
            "{newer}"
        );
        let text = preview_of(window);
        assert!(
            text.contains(HEAD_SHA) && !text.contains(NEWER_HEAD_SHA),
            "{text}"
        );
    })
    .unwrap();
    press(cx, handle, "escape");

    press(cx, handle, "secondary-shift-u");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-update-summary").is_some()
            && window.try_find("proofread-revision-notice").is_none()
    });
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let row = row_with(window, FIRST);
        assert!(row.contains("not found in this review"), "{row}");
    })
    .unwrap();
    assert_eq!(
        ticks_of(cx, handle, "finding-1"),
        (None, Some(true)),
        "GitHub cannot take it, and a handoff quotes it instead of anchoring a comment"
    );
    begin_handoff(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            handoff_tick(window, "finding-1"),
            Some(true),
            "the unmatched finding is ticked for the handoff"
        );
        assert_ne!(
            window
                .find("proofread-finish-handoff-tick/finding-1")
                .disabled(),
            Some(true)
        );
        let row = label_of(window, "proofread-finish-handoff-finding/finding-1").unwrap();
        assert!(row.contains("cannot go to GitHub"), "{row}");
    })
    .unwrap();
    support::choose_finish_destination(cx, handle, 0);
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-finish-tick/finding-1").is_none(),
            "GitHub offers no tick for it"
        );
        assert!(window.try_find("proofread-finish-cannot").is_some());
    })
    .unwrap();
    support::choose_finish_destination(cx, handle, 1);
    preview_holds(cx, handle, "was not found in the revisions");
    let text = preview(cx, handle);
    for wanted in [
        NEWER_HEAD_SHA,
        &format!("written against earlier revisions (base `{BASE_SHA}`, head `{HEAD_SHA}`)"),
        "| fn two_reader() {}",
        "its line was not found in the revisions described above",
        "its number and side belong to the earlier revisions",
        FIRST,
    ] {
        assert!(text.contains(wanted), "{wanted:?} in:\n{text}");
    }
    assert!(
        text.contains(
            "### 1. Line 2 of `src/lib.rs`, modified side, as written on earlier revisions"
        ),
        "{text}"
    );
    assert!(
        text.contains("on the modified side of the earlier revisions; `>` marks line 2"),
        "{text}"
    );
    assert!(
        !text.contains("(the head of the comparison)"),
        "the quoted line is not described as the head being read: {text}"
    );
    assert!(github.writes().is_empty());
}

fn tab_to_field(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, label: &str) {
    for _ in 0..120 {
        window.render_frame(cx);
        let focused = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .any(|input| input.label() == Some(label) && input.focused() == Some(true));
        if focused {
            return;
        }
        window.press("tab", cx);
    }
    panic!("{label} is not reachable with Tab");
}

#[gpui_kit::test]
fn the_whole_handoff_is_done_from_the_keyboard(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    press(cx, handle, "secondary-k");
    type_text(cx, handle, "Agent handoff");
    press(cx, handle, "enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
    select_with_keyboard(cx, handle, "finding-1");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(false));
    })
    .unwrap();
    press(cx, handle, "space");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(true));
        assert_eq!(
            window
                .find("proofread-finish-handoff-tick/finding-1")
                .focused(),
            Some(true),
            "the control shows where the keyboard is"
        );
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        tab_to_field(window, cx, "Requested outcome of the handoff")
    })
    .unwrap();
    type_text(cx, handle, OUTCOME);
    after_the_pause(cx, handle);
    preview_holds(cx, handle, OUTCOME);
    cx.update_window(handle, |_, window, cx| {
        tab_to(window, cx, "proofread-finish-handoff-copy")
    })
    .unwrap();
    press(cx, handle, "enter");
    assert_eq!(clipboard(cx), Some(preview(cx, handle)));
    press(cx, handle, "tab");
    press(cx, handle, "enter");
    press(cx, handle, "down");
    press(cx, handle, "enter");
    cx.run_until_parked();
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Save cancelled. Nothing was written.")
    );
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-finish").is_none(), "Esc closes");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_panel_fits_the_default_and_the_minimum_window_and_its_preview_scrolls_inside(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    for (width, height) in [(1366., 768.), (640., 480.)] {
        cx.simulate_window_resize(
            handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
        );
        begin_handoff(cx, handle);
        preview_holds(cx, handle, FIRST);
        cx.update_window(handle, |_, window, _| {
            let viewport = window.viewport_size();
            let copy = window.find("proofread-finish-handoff-copy").bounds();
            let more = window
                .within("proofread-finish-handoff-more")
                .find("popup")
                .bounds();
            for (id, bounds) in [("Copy handoff", copy), ("its arrow", more)] {
                assert!(
                    bounds.left() >= gpui_kit::px(0.)
                        && bounds.right() <= viewport.width
                        && bounds.top() >= gpui_kit::px(0.)
                        && bounds.bottom() <= viewport.height,
                    "{id} is inside the {width}x{height} window: {bounds:?} in {viewport:?}"
                );
            }
            let panel = window.find("proofread-finish").bounds();
            assert!(
                panel.right() <= viewport.width,
                "no horizontal overflow: {panel:?}"
            );
        })
        .unwrap();
        press(cx, handle, "escape");
    }
}

#[gpui_kit::test]
fn a_local_branch_review_opens_finish_review_on_the_handoff_side_and_says_why_github_is_off(
    cx: &mut TestAppContext,
) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);
    write_line(cx, handle, "The local finding.");

    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let github = window.within("proofread-finish-destinations").find(0usize);
        assert_eq!(github.disabled(), Some(true), "GitHub is shown, disabled");
        let why = label_of(window, "proofread-finish-destination-reason").unwrap();
        assert!(why.contains("no pull request"), "{why}");
        assert_eq!(
            window
                .within("proofread-finish-destinations")
                .find(1usize)
                .selected(),
            Some(true),
            "the handoff side is chosen"
        );
        assert!(window.try_find("proofread-finish-send").is_none());
    })
    .unwrap();
    preview_holds(cx, handle, "The local finding.");
    support::choose_finish_destination(cx, handle, 0);
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-finish-send").is_none());
        assert!(window.try_find("proofread-finish-handoff-copy").is_some());
    })
    .unwrap();
    press(cx, handle, "escape");

    support::run_command_via(cx, handle, "Finish review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish-handoff-format").is_some()
    });
}

#[gpui_kit::test]
fn a_local_review_with_nothing_to_hand_off_says_how_far_it_got_and_offers_the_way_out(
    cx: &mut TestAppContext,
) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);

    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-nothing-to-hand-off")
            .is_some_and(|words| words.starts_with("0 of 2 files reviewed"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review"),
            "nothing is reviewed, so nothing is finished"
        );
        assert_eq!(
            label_of(window, "proofread-finish-nothing-to-hand-off").as_deref(),
            Some("0 of 2 files reviewed. Keep reading, or return to the repository.")
        );
        assert!(
            !all_labels(window)
                .iter()
                .any(|label| label.contains("Tick a finding")),
            "nothing asks for a finding to tick: {:?}",
            all_labels(window)
        );
        assert!(
            window.try_find("proofread-finish-destinations").is_none()
                && window
                    .try_find("proofread-finish-destination-reason")
                    .is_none(),
            "no provider tab and no advice where there is nothing to hand off"
        );
        assert!(window.try_find("proofread-finish-handoff-copy").is_none());
        assert!(window.try_find("proofread-finish-handoff-more").is_none());
        assert!(
            window
                .find("proofread-finish-done")
                .label()
                .is_some_and(|label| label.starts_with("Done: close Finish review")),
            "{:?}",
            window.find("proofread-finish-done").label()
        );
        assert!(
            window
                .find("proofread-finish-back-to-repository")
                .label()
                .is_some_and(|label| label.starts_with("Back to the repository:")),
            "{:?}",
            window.find("proofread-finish-back-to-repository").label()
        );
    })
    .unwrap();

    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    mark_reviewed(cx, handle);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-nothing-to-hand-off")
            .is_some_and(|words| words.starts_with("1 of 2 files reviewed"))
    });
    cx.update_window(handle, |_, window, _| {
        let words = label_of(window, "proofread-finish-nothing-to-hand-off").unwrap();
        assert!(words.starts_with("1 of 2 files reviewed"), "{words}");
        assert!(
            words.contains("Keep reading, or return to the repository."),
            "{words}"
        );
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review"),
            "half a review is not finished"
        );
    })
    .unwrap();

    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    mark_reviewed(cx, handle);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-nothing-to-hand-off")
            .is_some_and(|words| words.starts_with("2 of 2 files reviewed"))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Review finished")
        );
        let words = label_of(window, "proofread-finish-nothing-to-hand-off").unwrap();
        assert!(words.starts_with("2 of 2 files reviewed"), "{words}");
        assert!(
            words.contains("No findings. Your marks are saved on this device."),
            "{words}"
        );
        assert!(window.try_find("proofread-finish-destinations").is_none());
    })
    .unwrap();
    click(cx, handle, "proofread-finish-done");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-branch-title").is_some(),
            "Done leaves the review on screen"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_finished_local_review_returns_to_the_repository_from_the_receipt(cx: &mut TestAppContext) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);
    mark_reviewed(cx, handle);
    mark_reviewed(cx, handle);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-nothing-to-hand-off")
            .is_some_and(|words| words.starts_with("2 of 2 files reviewed"))
    });
    click(cx, handle, "proofread-finish-back-to-repository");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
            && window.try_find("proofread-branch-title").is_none()
            && support::can_compare(window)
    });
}

#[gpui_kit::test]
fn all_files_reviewed_with_a_paused_finding_is_not_called_finished(cx: &mut TestAppContext) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);

    press(cx, handle, "c");
    type_text(cx, handle, "Half a thought");
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-composer").is_none(),
            "the editor is closed and the words are kept"
        );
    })
    .unwrap();

    mark_reviewed(cx, handle);
    mark_reviewed(cx, handle);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-finish-nothing-to-hand-off")
            .is_some_and(|words| words.contains("A paused finding is kept for later."))
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review"),
            "kept words are not a finding, and the review is not finished"
        );
        let words = label_of(window, "proofread-finish-nothing-to-hand-off").unwrap();
        assert!(words.starts_with("2 of 2 files reviewed"), "{words}");
        assert!(
            words.contains("A paused finding is kept for later."),
            "{words}"
        );
        assert!(!words.contains("Your marks are saved"), "{words}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_local_review_with_no_findings_and_coverage_off_claims_no_completion(cx: &mut TestAppContext) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    support::prefer(state.path(), "off");
    let handle = open_local_review(cx, state.path(), &local);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-finish-nothing-to-hand-off")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-finish-heading").as_deref(),
            Some("Finish review")
        );
        assert_eq!(
            label_of(window, "proofread-finish-nothing-to-hand-off").as_deref(),
            Some("No findings. Nothing is sent anywhere."),
            "nothing is claimed about files when coverage is off"
        );
        assert!(window.find("proofread-finish-done").visible());
    })
    .unwrap();
}

fn open_restored_review(cx: &mut TestAppContext, state: &Path, local: &Local) -> AnyWindowHandle {
    let git_dir = std::fs::canonicalize(local.dir.path().join(".git")).unwrap();
    let worktree = std::fs::canonicalize(local.dir.path()).unwrap();
    let workspace = serde_json::json!({
        "version": 2,
        "recent_repositories": [
            { "repository": git_dir, "name": "project", "worktree": worktree }
        ],
        "active": { "repository": git_dir, "worktree": worktree },
        "review": {
            "branch": {
                "repository": git_dir,
                "target": { "name": "main", "id": local.main_tip },
                "feature": { "name": "topic", "id": local.topic_tip },
                "mode": "merge-base"
            },
            "tab": "files"
        }
    });
    std::fs::create_dir_all(state.join("state")).unwrap();
    std::fs::write(
        state.join("state/workspace.json"),
        serde_json::to_vec(&workspace).unwrap(),
    )
    .unwrap();
    cx.update(proofread::init);
    let store = proofread::StateStore::at(state.join("state/workspace.json"));
    let sources = ExtensionSources::at(state.join("plugins"), state.join("data"))
        .with_bundled_dir(bundled_plugins());
    let (handle, _view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-file-indicator").is_some()
            && window.try_find("proofread-branch-title").is_some()
            && window
                .try_find("proofread-sidebar-ref/refs/heads/main")
                .is_some()
    });
    handle
}

const NARROW_FINDING: &str =
    "NARROW: this sentence is long enough to wrap in the panel's own width, and it still goes on.";

#[gpui_kit::test]
fn the_panel_beside_a_reopened_branch_review_stays_inside_the_window_and_wraps_its_text(
    cx: &mut TestAppContext,
) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_restored_review(cx, state.path(), &local);
    // A finding is what gives the handoff side a document: without one the
    // panel is the receipt of a review with nothing to hand off, which has
    // little text to wrap.
    cx.update_window(handle, |_, window, cx| support::focus_main_area(window, cx))
        .unwrap();
    write_line(cx, handle, NARROW_FINDING);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            support::findings_tab_label(window).as_deref(),
            Some("Findings \u{b7} 1"),
            "the finding the handoff side needs was written"
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("s", cx);
        for _ in 0..4 {
            window.render_frame(cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .unwrap();
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });
    for (width, height) in [(0., 0.), (1366., 768.), (1260., 675.), (640., 480.)] {
        if width > 0. {
            cx.simulate_window_resize(
                handle,
                gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
            );
        }
        cx.run_until_parked();
        press(cx, handle, "s");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-finish-handoff-format").is_some()
        });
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
            let copy = window.find("proofread-finish-handoff-copy").bounds();
            assert!(
                copy.left() >= gpui_kit::px(0.) && copy.right() <= viewport.width,
                "Copy handoff is inside the {width}x{height} window: {copy:?}"
            );
            let id = "proofread-finish-close";
            let bounds = window.find(id).bounds();
            assert!(
                bounds.left() >= panel.left()
                    && bounds.right() <= panel.right()
                    && bounds.top() >= panel.top()
                    && bounds.bottom() <= panel.bottom(),
                "{id} is inside the panel at {width}x{height}: {bounds:?} in {panel:?}"
            );
            for (what, id) in [
                (
                    "the reason GitHub is off",
                    "proofread-finish-destination-reason",
                ),
                ("the format", "proofread-finish-handoff-format"),
            ] {
                let bounds = window.find(id).bounds();
                assert!(
                    bounds.left() >= panel.left() && bounds.right() <= panel.right(),
                    "{what} wraps inside the panel at {width}x{height}: {bounds:?} in {panel:?}"
                );
            }
        })
        .unwrap();
        press(cx, handle, "escape");
        settle_until(cx, handle, |window| {
            window.try_find("proofread-finish").is_none()
        });
    }
}

#[gpui_kit::test]
fn a_local_handoff_names_a_remote_added_after_the_repository_opened(cx: &mut TestAppContext) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);
    git2::Repository::open(local.dir.path())
        .unwrap()
        .remote("upstream", "https://example.com/team/project.git")
        .unwrap();

    write_line(cx, handle, "The local finding.");
    show_draft(cx, handle);
    begin_handoff(cx, handle);
    write_outcome(cx, handle, OUTCOME);
    preview_holds(cx, handle, OUTCOME);
    let text = preview(cx, handle);
    assert!(
        text.contains("`upstream`: `https://example.com/team/project.git`"),
        "the repository's remotes are read as the handoff is prepared:\n{text}"
    );
}

#[gpui_kit::test]
fn what_was_handed_off_starts_unticked_in_the_next_handoff(cx: &mut TestAppContext) {
    let local = local_repository();
    let state = tempfile::tempdir().unwrap();
    let handle = open_local_review(cx, state.path(), &local);

    write_line(cx, handle, "The first finding.");
    show_draft(cx, handle);
    begin_handoff(cx, handle);
    preview_holds(cx, handle, "The first finding.");
    click(cx, handle, "proofread-finish-handoff-copy");
    assert!(clipboard(cx).is_some_and(|text| text.contains("The first finding.")));
    press(cx, handle, "escape");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_none()
    });

    write_line(cx, handle, "The second finding.");
    show_draft(cx, handle);
    begin_handoff(cx, handle);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(false), "handed off");
        assert_eq!(handoff_tick(window, "finding-2"), Some(true), "new");
    })
    .unwrap();
    preview_holds(cx, handle, "The second finding.");
    assert!(!preview(cx, handle).contains("The first finding."));

    click(cx, handle, "proofread-finish-handoff-tick/finding-1");
    preview_holds(cx, handle, "The first finding.");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(handoff_tick(window, "finding-1"), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_outcome_continues_a_list(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let Reviewer {
        handle,
        environment: _environment,
        view: _view,
        ..
    } = reviewer(cx, github, None);
    write_line(cx, handle, FIRST);
    press(cx, handle, "s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-finish").is_some()
    });
    support::choose_finish_destination(cx, handle, 1);
    cx.update_window(handle, |_, window, cx| focus_outcome(window, cx))
        .unwrap();
    type_text(cx, handle, "- a");
    press(cx, handle, "enter");
    type_text(cx, handle, "b");
    cx.update_window(handle, |_, window, _| {
        let outcome = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Requested outcome of the handoff"))
            .and_then(|input| input.value().map(str::to_owned));
        assert_eq!(outcome.as_deref(), Some("- a\n- b"));
    })
    .unwrap();
}
