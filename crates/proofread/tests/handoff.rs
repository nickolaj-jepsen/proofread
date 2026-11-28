//! UI integration tests: hand selected findings to an agent as Markdown.
//!
//! Every test drives the production Proofread window as a reviewer does, with
//! the real bundled GitHub and Markdown handoff plugins, a controlled local
//! endpoint in place of GitHub, and real temporary repositories for local
//! review. What is asserted is what the reviewer sees and what actually leaves
//! the application: the preview text, the clipboard, the saved file and the
//! requests the endpoint received. Nothing here reaches github.com, the real
//! clipboard or a real user directory.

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

    /// Bundle a copy of the repository's plugins, changed by `change`.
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
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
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

fn labels_of(window: &gpui_kit::Window, role: Role) -> Vec<String> {
    window
        .find_all_by_role(role)
        .into_iter()
        .filter(|element| element.visible())
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

/// The text in the handoff dialog's preview field, exactly.
fn preview_of(window: &gpui_kit::Window) -> String {
    window
        .find_all_by_role(Role::MultilineTextInput)
        .into_iter()
        .find(|input| input.label() == Some("Handoff preview"))
        .and_then(|input| input.value().map(str::to_owned))
        .unwrap_or_default()
}

/// The row of the draft that holds `words`.
fn row_with(window: &gpui_kit::Window, words: &str) -> String {
    labels_of(window, Role::ListItem)
        .into_iter()
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("a draft row holding {words:?}"))
}

fn connect_account(cx: &mut TestAppContext, view: &Entity<proofread::Proofread>) {
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| host.connect_forge_account("github", TOKEN))
    })
    .expect("keep the account");
}

struct Reviewer {
    github: GitHub,
    environment: Environment,
    handle: AnyWindowHandle,
    view: Entity<proofread::Proofread>,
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
        view,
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

/// Open the handoff dialog from the keyboard and wait for its preview.
fn begin_handoff(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    press(cx, handle, "ctrl-alt-e");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-handoff").is_some()
    });
}

/// Wait until the preview holds `part`.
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

    // Two distinguishable findings, on two files.
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    show_draft(cx, handle);
    cx.update_window(handle, |_, window, _| {
        for words in [FIRST, SECOND] {
            let row = row_with(window, words);
            assert!(
                row.contains("Not selected for GitHub")
                    && row.contains("Not selected for the handoff"),
                "nothing is selected by default, for either destination, in words: {row}"
            );
        }
    })
    .unwrap();

    // The first goes to GitHub only; the second to the handoff only.
    click(cx, handle, "proofread-draft-select/finding-1");
    click(cx, handle, "proofread-draft-handoff/finding-2");
    cx.update_window(handle, |_, window, _| {
        let first = row_with(window, FIRST);
        let second = row_with(window, SECOND);
        assert!(first.contains("Selected for GitHub"), "{first}");
        assert!(first.contains("Not selected for the handoff"), "{first}");
        assert!(second.contains("Not selected for GitHub"), "{second}");
        assert!(second.contains("Selected for the handoff"), "{second}");
        let heading = label_of(window, "proofread-draft-heading").unwrap();
        assert!(heading.contains("1 selected for GitHub"), "{heading}");
        assert!(heading.contains("1 selected for the handoff"), "{heading}");
    })
    .unwrap();

    // A summary written for GitHub, which the handoff must never carry.
    press(cx, handle, "ctrl-alt-s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission").is_some()
    });
    type_text(cx, handle, GITHUB_SUMMARY);
    press(cx, handle, "escape");

    begin_handoff(cx, handle);
    type_text(cx, handle, OUTCOME);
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

    // Copy puts exactly the previewed text on the clipboard, and says only
    // what happened.
    press(cx, handle, "ctrl-enter");
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            label_of(window, "proofread-handoff-note").as_deref(),
            Some("Copied to the clipboard.")
        );
    })
    .unwrap();
    assert_eq!(clipboard(cx).as_deref(), Some(text.as_str()));
    assert!(
        github.writes().is_empty(),
        "exporting asks nothing of the endpoint: {:?}",
        github.writes()
    );

    // The private originals and both selections are as they were, and no
    // marker claims delivery.
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        let first = row_with(window, FIRST);
        let second = row_with(window, SECOND);
        assert!(first.contains("Selected for GitHub"), "{first}");
        assert!(second.contains("Selected for the handoff"), "{second}");
        assert!(second.contains("Private: never sent"), "{second}");
        assert!(
            !second.to_lowercase().contains("sent to github"),
            "{second}"
        );
    })
    .unwrap();

    // Submitting the first to GitHub does not carry the second.
    press(cx, handle, "ctrl-alt-s");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission").is_some()
    });
    press(cx, handle, "ctrl-alt-1");
    press(cx, handle, "ctrl-enter");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-submission-confirmation")
            .is_some()
    });
    press(cx, handle, "ctrl-shift-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-submission-accepted").is_some()
    });
    let posts = github.review_posts();
    assert_eq!(posts.len(), 1);
    let body = posts[0].body.clone().unwrap();
    assert!(body.contains(FIRST), "{body}");
    assert!(!body.contains(SECOND), "{body}");
}

/// A reviewer who wrote FIRST and SECOND, chose only SECOND for the handoff,
/// and has the dialog open on its preview.
fn second_in_the_dialog(cx: &mut TestAppContext, reviewer: &Reviewer) {
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    press(cx, handle, "]");
    write_line(cx, handle, SECOND);
    show_draft(cx, handle);
    click(cx, handle, "proofread-draft-handoff/finding-2");
    begin_handoff(cx, handle);
    preview_holds(cx, handle, SECOND);
}

/// Answer the save prompt with `path`.
fn choose_save_path(cx: &mut TestAppContext, handle: AnyWindowHandle, path: PathBuf) {
    cx.run_until_parked();
    cx.simulate_new_path_selection(move |_| Some(path));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .expect("render");
}

fn note_of(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
    cx.update_window(handle, |_, window, _| {
        label_of(window, "proofread-handoff-note")
    })
    .unwrap()
}

#[gpui_kit::test]
fn what_is_previewed_is_what_is_copied_and_what_is_saved_and_nothing_is_recorded_as_sent(
    cx: &mut TestAppContext,
) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    second_in_the_dialog(cx, &reviewer);
    type_text(cx, handle, OUTCOME);
    preview_holds(cx, handle, OUTCOME);
    let shown = preview(cx, handle);
    let before = reviewer.github.received().len();

    click(cx, handle, "proofread-handoff-copy");
    assert_eq!(clipboard(cx).as_deref(), Some(shown.as_str()));
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Copied to the clipboard.")
    );

    // Save asks the platform where, proposes nothing it was not asked, and
    // writes exactly the previewed text.
    let target = reviewer.environment.directory.path().join("task.md");
    click(cx, handle, "proofread-handoff-save");
    choose_save_path(cx, handle, target.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-handoff-note").is_some_and(|note| note.starts_with("Saved to"))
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

    // Copying again is allowed: nothing was used up, nothing delivered.
    click(cx, handle, "proofread-handoff-copy");
    assert_eq!(preview(cx, handle), shown, "the preview did not change");
    assert_eq!(
        reviewer.github.received().len(),
        before,
        "exporting contacts nothing"
    );

    // Nothing says it was sent: no marker, no publication record.
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        let second = row_with(window, SECOND);
        assert!(second.contains("Private: never sent"), "{second}");
        assert!(second.contains("Selected for the handoff"), "{second}");
        assert!(second.contains("Not selected for GitHub"), "{second}");
    })
    .unwrap();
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
fn a_save_that_fails_says_so_and_a_cancelled_prompt_writes_nothing(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    second_in_the_dialog(cx, &reviewer);
    let shown = preview(cx, handle);

    // The reviewer closes the save prompt.
    press(cx, handle, "ctrl-shift-s");
    cx.run_until_parked();
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(
        note_of(cx, handle).as_deref(),
        Some("Save cancelled. Nothing was written.")
    );

    // A destination that cannot be written.
    let missing = reviewer
        .environment
        .directory
        .path()
        .join("no-such-directory/task.md");
    click(cx, handle, "proofread-handoff-save");
    choose_save_path(cx, handle, missing.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-handoff-note").is_some_and(|note| note.starts_with("Could not"))
    });
    let note = note_of(cx, handle).unwrap();
    assert!(note.contains(&missing.display().to_string()), "{note}");
    assert!(note.ends_with("Nothing was written."), "{note}");
    assert!(!missing.exists());

    // A failed save leaves everything as it was, and the reviewer may try again.
    assert_eq!(preview(cx, handle), shown);
    let target = reviewer.environment.directory.path().join("again.md");
    click(cx, handle, "proofread-handoff-save");
    choose_save_path(cx, handle, target.clone());
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-handoff-note").is_some_and(|note| note.starts_with("Saved"))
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
fn nothing_selected_means_nothing_to_copy_or_save_and_the_dialog_says_why(cx: &mut TestAppContext) {
    let github = GitHub::serving([pull_request()]);
    let reviewer = reviewer(cx, github, None);
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    click_when_shown(cx, handle);
    begin_handoff(cx, handle);
    cx.update_window(handle, |_, window, _| {
        let selected = label_of(window, "proofread-handoff-selected").unwrap();
        assert!(
            selected.starts_with("No findings are selected"),
            "{selected}"
        );
        assert!(label_of(window, "proofread-handoff-blocked").is_some());
        assert_eq!(window.find("proofread-handoff-copy").disabled(), Some(true));
        assert_eq!(window.find("proofread-handoff-save").disabled(), Some(true));
        assert_eq!(preview_of(window), "");
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    assert_eq!(clipboard(cx), None, "nothing reached the clipboard");
    cx.update_window(handle, |_, window, _| {
        assert!(
            label_of(window, "proofread-handoff-note")
                .is_some_and(|note| note.contains("No finding")),
            "pressing copy says why it did nothing"
        );
    })
    .unwrap();
}

/// Show the draft, as a reviewer who has not yet chosen anything does.
fn click_when_shown(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    show_draft(cx, handle);
}

/// A reviewer whose bundled plugins were changed, with SECOND chosen.
fn with_changed_formatter(cx: &mut TestAppContext, change: impl FnOnce(&Path)) -> Reviewer {
    let github = GitHub::serving([pull_request()]);
    let environment = Environment::new(github.url()).with_plugins(change);
    let reviewer = reviewer(cx, github, Some(environment));
    let handle = reviewer.handle;
    write_line(cx, handle, FIRST);
    show_draft(cx, handle);
    click(cx, handle, "proofread-draft-handoff/finding-1");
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
        let format = label_of(window, "proofread-handoff-format").unwrap();
        assert!(
            format.starts_with("No handoff format is available"),
            "{format}"
        );
        assert_eq!(window.find("proofread-handoff-copy").disabled(), Some(true));
        assert_eq!(window.find("proofread-handoff-save").disabled(), Some(true));
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    assert_eq!(clipboard(cx), None);
    press(cx, handle, "escape");
    cx.update_window(handle, |_, window, _| {
        let row = row_with(window, FIRST);
        assert!(
            row.contains("Selected for the handoff"),
            "the selection is kept: {row}"
        );
    })
    .unwrap();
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
            label_of(window, "proofread-handoff-format")
                .unwrap()
                .starts_with("No handoff format is available")
        );
        assert_eq!(preview_of(window), "", "nothing stale is shown");
        let selected = label_of(window, "proofread-handoff-selected").unwrap();
        assert!(selected.starts_with("1 finding selected"), "{selected}");
    })
    .unwrap();
    // The GitHub provider, which is another package, is still there.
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
            "function format(request, contract, document) {",
            "function format(request, contract, document) {\n  throw new Error(\"the formatter broke\");",
        );
        assert_ne!(broken, source);
        std::fs::write(main, broken).unwrap();
    });
    let handle = reviewer.handle;
    begin_handoff(cx, handle);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-handoff-failed").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let failure = label_of(window, "proofread-handoff-failed").unwrap();
        assert!(failure.contains("the formatter broke"), "{failure}");
        assert!(failure.contains("untouched"), "{failure}");
        assert_eq!(preview_of(window), "");
        assert_eq!(window.find("proofread-handoff-copy").disabled(), Some(true));
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    assert_eq!(clipboard(cx), None);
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
        assert_eq!(window.find("proofread-handoff-copy").disabled(), Some(true));
        assert!(label_of(window, "proofread-handoff-preparing").is_some());
    })
    .unwrap();
    press(cx, handle, "ctrl-enter");
    assert_eq!(clipboard(cx), None, "it is never exported");
}
