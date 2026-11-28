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
