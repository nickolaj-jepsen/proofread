#[path = "settings/code.rs"]
mod code;
#[path = "settings/keyboard.rs"]
mod keyboard;

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, VisualTestContext, Window,
};
use proofread_extensions::ExtensionSources;

use crate::support;
use crate::support::plugins::{bundled_plugins, copy_directory};

use proofread_github_standin::{GitHub, PrFile, PullRequest};

const PR_URL: &str = "https://github.com/octo/proofread/pull/12";
const HEAD_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";
const NEWER_HEAD_SHA: &str = "1234567890abcdef1234567890abcdef12345678";
const TOKEN: &str = "ghp_exampleAccessToken0123456789";
const CHANGED: usize = 30;

fn line(number: usize) -> String {
    format!("fn line_{number:02}() {{}}")
}

fn long_line() -> String {
    format!("// {}", "a long line ".repeat(60).trim_end())
}

/// Sixty lines, of which one changes and one that is long is added after it.
fn library(changed: bool) -> &'static str {
    let mut text = String::new();
    for number in 1..=60 {
        if changed && number == CHANGED {
            text.push_str("fn changed() {}\n");
            text.push_str(&long_line());
        } else {
            text.push_str(&line(number));
        }
        text.push('\n');
    }
    text.leak()
}

fn pull_request() -> PullRequest {
    PullRequest {
        owner: "octo",
        repo: "proofread",
        number: 12,
        title: "Add the pull request reader",
        body: None,
        base_ref: "main",
        base_sha: "b0a1c2d3e4f5061728394a5b6c7d8e9f00112233",
        head_ref: "pr-reader",
        head_sha: HEAD_SHA,
        merge_base_sha: "5a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7",
        files: ["src/lib.rs", "src/next.rs"]
            .map(|path| PrFile {
                path,
                previous: None,
                status: "modified",
                old: Some(library(false)),
                new: Some(library(true)),
            })
            .into(),
    }
}

/// The bundled plugins, with a second handoff format beside the first.
fn plugins_with_two_formats(root: &Path) -> PathBuf {
    let bundled = root.join("bundled");
    copy_directory(&bundled_plugins(), &bundled);
    let second = bundled.join("plain-handoff");
    copy_directory(&bundled.join("markdown-handoff"), &second);
    for (file, from, to) in [
        (
            "gpui-shell.json",
            "dev.proofread.markdown-handoff",
            "dev.proofread.plain-handoff",
        ),
        (
            "main.js",
            "const FORMAT = \"markdown\";",
            "const FORMAT = \"plain\";",
        ),
        (
            "main.js",
            "const FORMAT_TITLE = \"Markdown\";",
            "const FORMAT_TITLE = \"Plain Markdown\";",
        ),
    ] {
        let file = second.join(file);
        let text = std::fs::read_to_string(&file).expect("the plugin");
        assert!(text.contains(from), "{from}");
        std::fs::write(&file, text.replace(from, to)).expect("change the plugin");
    }
    bundled
}

/// Keep it bound for the whole test: it owns the state directory.
struct Reviewer {
    github: GitHub,
    root: tempfile::TempDir,
    handle: AnyWindowHandle,
}

impl Reviewer {
    fn opening(cx: &mut TestAppContext, prepare: impl FnOnce(&Path) -> Option<PathBuf>) -> Self {
        cx.executor().allow_parking();
        let github = GitHub::serving([pull_request()]);
        let root = tempfile::tempdir().expect("temporary directory");
        let bundled = prepare(root.path()).unwrap_or_else(bundled_plugins);
        let sources = ExtensionSources::at(root.path().join("plugins"), root.path().join("data"))
            .with_bundled_dir(bundled)
            .with_forge_api_base("github", github.url());
        cx.update(proofread::init);
        let store = proofread::StateStore::at(root.path().join("state/workspace.json"));
        let (handle, view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
        cx.update(|cx| {
            let host = view.read(cx).extensions().clone();
            host.update(cx, |host, _| {
                host.keep_forge_account_unchecked("github", TOKEN)
            })
        })
        .expect("keep the account");
        let reviewer = Self {
            github,
            root,
            handle,
        };
        reviewer.open_pull_request(cx);
        reviewer.until(cx, "the review", |window| {
            shows(window, "proofread-file-indicator") && shows(window, "proofread-write-finding")
        });
        reviewer
    }

    fn new(cx: &mut TestAppContext) -> Self {
        Self::opening(cx, |_| None)
    }

    fn preferring(cx: &mut TestAppContext, values: &str) -> Self {
        Self::opening(cx, |root| {
            support::write_preferences(&root.join("state/workspace.json"), values);
            None
        })
    }

    fn until(&self, cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&Window) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if self.frame(cx, |window| done(window)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let seen = self.frame(cx, |window| {
            window
                .elements()
                .into_iter()
                .filter(|element| element.visible())
                .filter_map(|element| support::name(&element).map(str::to_owned))
                .collect::<Vec<_>>()
        });
        panic!("{what} did not come within 30 s; the window shows {seen:#?}");
    }

    fn frame<T>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Window) -> T) -> T {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            read(window)
        })
        .expect("render")
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| window.press(key, cx))
            .expect("press");
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    fn write(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.handle, |_, window, cx| window.input(text, cx))
            .expect("type");
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    /// Begins a finding on a line of the new side below the first change.
    fn compose_on(&self, cx: &mut TestAppContext, line: usize) {
        self.press(cx, "n");
        for _ in 0..40 {
            let on = cx
                .update_window(self.handle, |_, window, cx| {
                    window.press("c", cx);
                    window.render_frame(cx);
                    label_of(window, "proofread-composer-scope-line")
                })
                .expect("write a finding");
            if on.is_some_and(|scope| scope.contains(&line.to_string())) {
                return;
            }
            self.press(cx, "escape");
            self.press(cx, "down");
        }
        panic!("line {line} was not reached");
    }

    fn open_pull_request(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-shift-p", cx);
            window.render_frame(cx);
            window.input(PR_URL, cx);
            window.press("enter", cx);
        })
        .expect("open the pull request");
    }

    fn keyboard_is_in(&self, cx: &mut TestAppContext, id: &str) -> bool {
        self.frame(cx, focus_of)
            .is_some_and(|focused| focused.contains(id))
    }

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            let target = window.find(id.to_owned());
            assert!(target.visible(), "{id} is in view");
            window.click(id.to_owned(), cx);
        })
        .unwrap_or_else(|error| panic!("click {id}: {error}"));
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    fn click_named(&self, cx: &mut TestAppContext, name: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            let center = window
                .find_all_by_label(name)
                .into_iter()
                .find(|element| element.visible())
                .unwrap_or_else(|| panic!("a control named {name}"))
                .bounds()
                .center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
        })
        .expect("click");
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    fn choose(&self, cx: &mut TestAppContext, setting: &str, option: usize) {
        self.click(cx, &format!("proofread-setting/{setting}"));
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("popup-menu").click(option, cx);
        })
        .expect("choose from the menu");
        cx.run_until_parked();
        self.frame(cx, |_| ());
    }

    /// Through the palette, at the setting the command is about.
    fn settings_at(&self, cx: &mut TestAppContext, command: &str) {
        self.press(cx, "secondary-k");
        self.write(cx, &format!("Settings: {command}"));
        self.press(cx, "enter");
        cx.run_until_parked();
        assert!(self.frame(cx, is_open), "{command} opens the settings");
    }

    fn preferences(&self) -> PathBuf {
        support::preferences_beside(&self.root.path().join("state/workspace.json"))
    }

    fn saved(&self, cx: &mut TestAppContext) -> serde_json::Value {
        cx.run_until_parked();
        let text = std::fs::read_to_string(self.preferences()).expect("the preferences");
        serde_json::from_str(&text).expect("a document")
    }

    fn ready_to_send(&self, cx: &mut TestAppContext) {
        self.press(cx, "s");
        self.until(cx, "the Finish panel", |window| {
            shows(window, "proofread-finish")
        });
        self.click(cx, "proofread-finish-verdict/approve");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        self.until(cx, "the prepared review", |window| {
            shows(window, "proofread-finish-ready")
        });
    }
}

fn shows(window: &Window, id: &str) -> bool {
    window.try_find(id.to_owned()).is_some()
}

fn is_open(window: &Window) -> bool {
    shows(window, "proofread-settings-pages")
}

fn dialogs(window: &Window) -> usize {
    window.find_all_by_role(Role::Dialog).len()
}

fn label_of(window: &Window, id: &str) -> Option<String> {
    window
        .try_find(id.to_owned())
        .and_then(|element| element.label().map(str::to_owned))
}

fn row_is_seen(window: &Window, id: &str) -> bool {
    window
        .try_find(format!("proofread-setting-field/{id}"))
        .is_some_and(|row| row.visible())
}

fn about(window: &Window, id: &str) -> String {
    window
        .find(format!("proofread-setting-field/{id}"))
        .description()
        .unwrap_or_default()
        .to_owned()
}

fn has_line(window: &Window, text: &str) -> bool {
    !support::find_all_by_name(window, text).is_empty()
}

fn focus_of(window: &Window) -> Option<String> {
    window
        .elements()
        .into_iter()
        .rfind(|element| element.focused() == Some(true))
        .map(|element| format!("{:?}", element.path()))
}

#[gpui_kit::test]
fn the_settings_open_by_key_button_and_command_once_and_give_the_keyboard_back(
    cx: &mut TestAppContext,
) {
    let reviewer = Reviewer::new(cx);
    let before = reviewer.frame(cx, focus_of);
    assert!(before.is_some(), "the review has the keyboard");

    for way in ["key", "gear", "command"] {
        match way {
            "key" => reviewer.press(cx, "secondary-,"),
            "gear" => reviewer.click(cx, "proofread-settings"),
            _ => support::run_command_via(cx, reviewer.handle, "Settings…"),
        }
        cx.run_until_parked();
        reviewer.frame(cx, |window| {
            assert!(is_open(window), "{way}");
            assert_eq!(dialogs(window), 1, "{way}");
            assert_ne!(focus_of(window), before, "{way}: the keyboard is in them");
        });
        reviewer.press(cx, "secondary-,");
        assert_eq!(reviewer.frame(cx, dialogs), 1, "a second one never opens");
        reviewer.press(cx, "escape");
        reviewer.until(cx, "the review alone", |window| {
            !is_open(window) && dialogs(window) == 0
        });
        assert_eq!(reviewer.frame(cx, focus_of), before, "{way}");
    }

    reviewer.press(cx, "secondary-,");
    reviewer.press(cx, "secondary-k");
    reviewer.frame(cx, |window| {
        assert!(!is_open(window), "the palette takes their place");
        assert!(shows(window, "proofread-picker"));
        assert_eq!(dialogs(window), 1);
    });
}

#[gpui_kit::test]
fn a_command_opens_the_settings_at_its_setting_and_the_search_finds_one(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.press(cx, "secondary-,");
    reviewer.frame(cx, |window| {
        assert!(row_is_seen(window, "theme"));
        assert!(!row_is_seen(window, "handoff-format"));
    });
    reviewer.press(cx, "escape");
    reviewer.settings_at(cx, "handoff format");
    reviewer.frame(cx, |window| {
        assert!(row_is_seen(window, "handoff-format"));
        assert!(!row_is_seen(window, "theme"));
    });
    assert!(reviewer.keyboard_is_in(cx, "proofread-setting/handoff-format"));

    reviewer.press(cx, "secondary-,");
    reviewer.write(cx, "wrap");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    reviewer.until(cx, "the one that matches", |window| {
        row_is_seen(window, "wrap-lines")
            && !row_is_seen(window, "theme")
            && !row_is_seen(window, "handoff-format")
    });
    reviewer.press(cx, "escape");
    assert!(reviewer.frame(cx, is_open), "Esc clears the search first");
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the review", |window| !is_open(window));
}

#[gpui_kit::test]
fn a_command_gives_the_keyboard_to_the_control_of_its_setting(cx: &mut TestAppContext) {
    let reviewer = Reviewer::preferring(cx, r#""coverage": "off", "wrap_lines": false"#);
    for (command, control) in [
        ("theme", "proofread-setting-theme"),
        ("code font", "proofread-setting-code-font"),
        // Changed, so a button to reset it stands by the control.
        ("wrap long lines", "proofread-setting/wrap-lines"),
        ("mark files Reviewed", "proofread-setting-coverage"),
        (
            "folder for saved handoffs",
            "proofread-setting/handoff-folder",
        ),
    ] {
        reviewer.settings_at(cx, command);
        assert!(
            reviewer.keyboard_is_in(cx, control),
            "{command}: {:?}",
            reviewer.frame(cx, focus_of)
        );
    }
    reviewer.settings_at(cx, "wrap long lines");
    reviewer.press(cx, "space");
    reviewer.frame(cx, |window| {
        assert_eq!(
            window.find("proofread-setting/wrap-lines").checked(),
            Some(true)
        );
    });
}

#[gpui_kit::test]
fn review_keys_do_nothing_behind_the_settings(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.ready_to_send(cx);
    reviewer.press(cx, "secondary-,");
    // In the search field, then on a control that takes no text.
    for place in ["search", "switch"] {
        if place == "switch" {
            reviewer.click(cx, "proofread-setting/wrap-lines");
        }
        for key in ["secondary-shift-enter", "secondary-enter"] {
            reviewer.press(cx, key);
        }
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(reviewer.github.review_posts().is_empty(), "{place}");
        assert!(reviewer.frame(cx, is_open), "{place}");
    }
    for key in ["r", "c", "v", "]", "g", "f"] {
        reviewer.press(cx, key);
    }
    reviewer.frame(cx, |window| {
        assert!(is_open(window));
        assert!(
            window
                .find_all_by_role(Role::MultilineTextInput)
                .iter()
                .all(|input| input.label() != Some("Finding text")),
            "no finding was begun"
        );
    });
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the panel", |window| {
        !is_open(window) && shows(window, "proofread-finish-ready")
    });
    assert!(reviewer.github.review_posts().is_empty());
    assert!(
        reviewer.frame(cx, |window| window
            .find_all_by_label("Reviewed")
            .iter()
            .all(|mark| mark.checked() != Some(true))),
        "no file was marked"
    );
}

#[gpui_kit::test]
fn an_answer_that_arrives_behind_the_settings_leaves_them_the_keyboard(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.ready_to_send(cx);
    let hold = reviewer.github.hold_next_review();
    reviewer.press(cx, "secondary-shift-enter");
    let github = &reviewer.github;
    reviewer.until(cx, "the review at GitHub", |_| {
        github.review_posts().len() == 1
    });
    reviewer.press(cx, "secondary-,");
    let keyboard = reviewer.frame(cx, focus_of);
    reviewer.frame(cx, |window| {
        assert!(!shows(window, "proofread-finish-accepted"));
    });
    hold.release();
    reviewer.until(cx, "the sent review", |window| {
        shows(window, "proofread-finish-accepted")
    });
    for _ in 0..5 {
        cx.run_until_parked();
        reviewer.frame(cx, |window| {
            assert!(is_open(window));
            assert_eq!(focus_of(window), keyboard);
        });
    }
    assert_eq!(reviewer.github.review_posts().len(), 1);
}

#[gpui_kit::test]
fn a_repository_chosen_before_the_settings_opened_waits_until_they_close(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let repository = reviewer.root.path().join("other");
    git2::Repository::init(&repository).expect("a repository");
    reviewer.press(cx, "secondary-o");
    assert!(cx.did_prompt_for_paths());
    reviewer.press(cx, "secondary-,");
    let keyboard = reviewer.frame(cx, focus_of);
    cx.simulate_path_prompt_response(|_| Some(vec![repository]));
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    reviewer.frame(cx, |window| {
        assert!(is_open(window));
        assert!(shows(window, "proofread-write-finding"), "the same review");
        assert_eq!(focus_of(window), keyboard);
    });
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the repository", |window| {
        !is_open(window) && !shows(window, "proofread-write-finding")
    });
}

#[gpui_kit::test]
fn what_waits_for_the_settings_waits_for_the_palette_that_replaced_them(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let empty = reviewer.root.path().join("empty");
    std::fs::create_dir(&empty).expect("a folder that is no repository");
    reviewer.press(cx, "secondary-o");
    reviewer.press(cx, "secondary-,");
    cx.simulate_path_prompt_response(|_| Some(vec![empty]));
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let problem = |window: &Window| shows(window, "proofread-repository-problem");
    reviewer.press(cx, "secondary-k");
    for _ in 0..5 {
        cx.run_until_parked();
        reviewer.frame(cx, |window| {
            assert!(shows(window, "proofread-picker") && !problem(window));
            assert_eq!(dialogs(window), 1);
        });
    }
    reviewer.press(cx, "escape");
    reviewer.until(cx, "why the folder did not open", problem);
    assert_eq!(reviewer.frame(cx, dialogs), 1);
}

#[gpui_kit::test]
fn the_look_changes_at_once_is_saved_and_can_be_reset(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let look = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let theme = cx.theme();
            (
                theme.is_dark(),
                theme.font_size.as_f32(),
                theme.mono_font_size.as_f32(),
            )
        })
    };
    let before = look(cx);
    reviewer.press(cx, "secondary-,");
    let other = if before.0 { "Light" } else { "Dark" };
    let other_words = other.to_lowercase();
    reviewer.frame(cx, |window| {
        assert!(!shows(window, "proofread-setting-reset/theme"));
    });
    reviewer.click_named(cx, other);
    assert_eq!(look(cx).0, !before.0);

    reviewer.click(cx, "proofread-setting/interface-size/Increase");
    assert!((look(cx).1 / before.1 - 1.1).abs() < 0.01);
    reviewer.press(cx, "secondary-=");
    reviewer.frame(cx, |window| {
        assert_eq!(
            label_of(window, "proofread-setting-value/interface-size").as_deref(),
            Some("125%"),
            "the keys and the row change one value"
        );
    });
    reviewer.press(cx, "secondary-0");
    assert_eq!(look(cx).1, before.1);

    reviewer.click(cx, "proofread-setting/code-size/Increase");
    reviewer.click(cx, "proofread-setting/code-size/Increase");
    assert!(look(cx).2 > before.2);
    reviewer.click_named(cx, if before.0 { "Dark" } else { "Light" });
    assert!(look(cx).2 > before.2, "the theme keeps the size of code");
    reviewer.click_named(cx, other);

    let saved = reviewer.saved(cx);
    assert_eq!(saved["theme"], other_words.as_str());
    let code_size = saved["code_size"].as_u64().expect("the size of code");
    assert!(code_size > 100);

    for setting in ["theme", "code-size"] {
        reviewer.click(cx, &format!("proofread-setting-reset/{setting}"));
    }
    reviewer.frame(cx, |window| {
        assert!(!shows(window, "proofread-setting-reset/code-size"));
    });
    assert_eq!(look(cx).2, before.2);
    let saved = reviewer.saved(cx);
    assert!(saved.get("theme").is_none() && saved.get("code_size").is_none());
}

#[gpui_kit::test]
fn long_lines_and_unchanged_lines_follow_their_settings_in_the_open_review(
    cx: &mut TestAppContext,
) {
    let reviewer = Reviewer::new(cx);
    let long = long_line();
    let height = |window: &Window| {
        support::find_all_by_name(window, &long)
            .first()
            .map(|line| line.bounds().size.height)
    };
    let wrapped = reviewer.frame(cx, height).expect("the long line");
    reviewer.settings_at(cx, "wrap long lines");
    reviewer.click(cx, "proofread-setting/wrap-lines");
    reviewer.until(cx, "one row for the long line", |window| {
        height(window).is_some_and(|height| height < wrapped)
    });

    reviewer.settings_at(cx, "unchanged lines");
    // Below the change: the view holds still, so what is added above it stands
    // out of sight.
    let ends_at = |window: &Window, last: usize| {
        has_line(window, &line(last)) && !has_line(window, &line(last + 1))
    };
    reviewer.frame(cx, |window| assert!(ends_at(window, CHANGED + 3)));
    reviewer.choose(cx, "unchanged-lines", 1);
    reviewer.until(cx, "ten lines", |window| ends_at(window, CHANGED + 10));
    reviewer.choose(cx, "unchanged-lines", 3);
    reviewer.until(cx, "the whole file", |window| {
        has_line(window, &line(CHANGED + 11))
            && !window
                .elements()
                .iter()
                .filter_map(support::name)
                .any(|name| name.contains("unchanged line"))
    });
    let saved = reviewer.saved(cx);
    assert_eq!(saved["wrap_lines"], false);
    assert_eq!(saved["unchanged_lines"], "whole_file");
    assert_eq!(reviewer.frame(cx, dialogs), 1);
}

fn wheel(cx: &mut TestAppContext, reviewer: &Reviewer, right: f32, down: f32) {
    cx.update_window(reviewer.handle, |_, window, cx| {
        window.scroll(
            "diff-body",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                gpui_kit::px(-right),
                gpui_kit::px(-down),
            )),
            cx,
        );
    })
    .expect("scroll the diff");
    for _ in 0..3 {
        cx.run_until_parked();
        reviewer.frame(cx, |_| ());
    }
}

#[gpui_kit::test]
fn a_finding_stays_under_its_line_unwrapped_scrolled_sideways_and_among_more_lines(
    cx: &mut TestAppContext,
) {
    let reviewer = Reviewer::preferring(cx, r#""wrap_lines": false"#);
    let long = long_line();
    let place = |window: &Window, id: &str| {
        let line = support::find_all_by_name(window, &long)
            .into_iter()
            .find(|line| line.visible())
            .expect("the long line")
            .bounds();
        let under = window.find(id.to_owned()).bounds();
        let right = window.viewport_size().width;
        assert!(
            (under.top() - line.bottom()).as_f32().abs() < 24.,
            "{id} is under its line: {under:?}, {line:?}"
        );
        assert!(
            under.left().as_f32() >= 0. && under.right() <= right,
            "{id} is in the window whole: {under:?}"
        );
        (under.left(), line.left())
    };
    reviewer.compose_on(cx, CHANGED + 1);
    reviewer.frame(cx, |window| place(window, "proofread-composer"));
    reviewer.write(cx, "Too long a line");
    reviewer.press(cx, "secondary-enter");
    let card = "proofread-finding/finding-1";
    let before = reviewer.frame(cx, |window| place(window, card));

    wheel(cx, &reviewer, 300., 0.);
    let after = reviewer.frame(cx, |window| place(window, card));
    assert!(after.1 < before.1, "the line went sideways");
    assert_eq!(after.0, before.0, "its finding did not");

    for (option, last) in [
        (1, CHANGED + 10),
        (2, CHANGED + 25),
        (3, 60),
        (0, CHANGED + 3),
    ] {
        reviewer.settings_at(cx, "unchanged lines");
        reviewer.choose(cx, "unchanged-lines", option);
        reviewer.press(cx, "escape");
        cx.run_until_parked();
        reviewer.until(cx, "the finding under its line", |window| {
            shows(window, card)
        });
        reviewer.frame(cx, |window| {
            place(window, card);
            assert!(has_line(window, &line(CHANGED + 3)), "option {option}");
            if last == CHANGED + 3 {
                assert!(!has_line(window, &line(CHANGED + 4)));
            }
        });
    }
}

/// The new side is one line longer from the change on.
fn line_at(number: usize) -> String {
    line(number - 1)
}

#[gpui_kit::test]
fn what_is_written_far_past_the_last_change_stays_among_fewer_lines(cx: &mut TestAppContext) {
    const FOUND: usize = CHANGED + 14;
    const WRITING: usize = CHANGED + 20;
    let [first, second] = ["proofread-finding/finding-1", "proofread-finding/finding-2"];
    let composer = "proofread-composer";
    for (wide, option) in [("25", 2), (r#""whole_file""#, 3)] {
        let cx = &mut cx.new_app();
        let reviewer = Reviewer::preferring(cx, &format!(r#""unchanged_lines": {wide}"#));
        reviewer.compose_on(cx, FOUND);
        reviewer.write(cx, "Why is this here?");
        reviewer.press(cx, "secondary-enter");
        reviewer.compose_on(cx, WRITING);
        reviewer.write(cx, "Half a thought");
        reviewer.settings_at(cx, "unchanged lines");
        reviewer.choose(cx, "unchanged-lines", 0);
        reviewer.until(cx, "fewer lines, up to the one in use", |window| {
            has_line(window, &line_at(WRITING)) && !has_line(window, &line_at(WRITING + 1))
        });
        reviewer.press(cx, "escape");
        cx.run_until_parked();
        reviewer.frame(cx, |window| {
            assert!(shows(window, composer), "{wide}");
        });
        assert!(reviewer.keyboard_is_in(cx, composer), "{wide}");
        reviewer.write(cx, ", and the rest");
        reviewer.press(cx, "secondary-enter");
        reviewer.until(cx, "the second finding", |window| shows(window, second));
        let both_are_under_their_lines = |cx: &mut TestAppContext| {
            for (card, line) in [(second, WRITING), (first, FOUND)] {
                let is_there =
                    |window: &Window| shows(window, card) && has_line(window, &line_at(line));
                for _ in 0..10 {
                    if reviewer.frame(cx, is_there) {
                        break;
                    }
                    wheel(cx, &reviewer, 0., -80.);
                }
                assert!(reviewer.frame(cx, is_there), "{wide}: {card}");
            }
        };
        both_are_under_their_lines(cx);

        // As fewer lines were set when the review was opened.
        support::run_command_via(cx, reviewer.handle, "Open sample review");
        reviewer.until(cx, "the sample", |window| {
            shows(window, "proofread-sample-notice")
        });
        reviewer.open_pull_request(cx);
        reviewer.until(cx, "the review", |window| {
            shows(window, "proofread-write-finding") && !shows(window, "proofread-sample-notice")
        });
        for _ in 0..20 {
            wheel(cx, &reviewer, 0., 400.);
        }
        reviewer.until(cx, "the lines up to the last finding", |window| {
            has_line(window, &line_at(WRITING)) && !has_line(window, &line_at(WRITING + 1))
        });
        both_are_under_their_lines(cx);
        reviewer.settings_at(cx, "unchanged lines");
        reviewer.choose(cx, "unchanged-lines", option);
        reviewer.until(cx, "more lines again", |window| {
            has_line(window, &line_at(WRITING + 1))
        });
    }
}

#[gpui_kit::test]
fn a_file_is_marked_once_read_with_lines_unwrapped_and_all_of_it_shown(cx: &mut TestAppContext) {
    let reviewer = Reviewer::preferring(
        cx,
        r#""wrap_lines": false, "unchanged_lines": "whole_file", "coverage": "automatic""#,
    );
    let total = |window: &Window| label_of(window, "proofread-files-coverage");
    let mut end_seen = false;
    for _ in 0..80 {
        let (end, marked) = reviewer.frame(cx, |window| {
            (
                window.elements().iter().any(|element| {
                    element.visible()
                        && support::name(element)
                            .is_some_and(|name| name == "End of the diff of src/lib.rs")
                }),
                total(window),
            )
        });
        end_seen |= end;
        if marked
            .as_deref()
            .is_some_and(|text| !text.starts_with("0 of "))
        {
            assert!(end_seen, "not before its end was on screen");
            assert_eq!(
                marked.as_deref(),
                Some("1 of 2 reviewed \u{b7} 1 automatically")
            );
            return;
        }
        wheel(cx, &reviewer, 0., 100.);
    }
    panic!("the first file was never marked");
}

#[gpui_kit::test]
fn how_files_become_reviewed_changes_in_the_open_review(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let has_marks = |window: &Window| !window.find_all_by_label("Reviewed").is_empty();
    assert!(reviewer.frame(cx, has_marks));
    reviewer.settings_at(cx, "mark files Reviewed");
    reviewer.frame(cx, |window| {
        let option = |mode: &str| {
            window
                .find(format!("proofread-setting-coverage/{mode}"))
                .checked()
        };
        assert_eq!(option("manual"), Some(true));
        assert_eq!(option("automatic"), Some(false));
    });
    reviewer.click(cx, "proofread-setting-coverage/off");
    reviewer.until(cx, "no marks", |window| !has_marks(window));
    assert_eq!(reviewer.saved(cx)["coverage"], "off");
    reviewer.click(cx, "proofread-setting-reset/coverage");
    reviewer.until(cx, "the marks", has_marks);
}

fn a_minute(cx: &mut TestAppContext, reviewer: &Reviewer) {
    for _ in 0..12 {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(6));
        cx.run_until_parked();
    }
    reviewer.frame(cx, |_| ());
}

#[gpui_kit::test]
fn a_pull_request_is_not_checked_unasked_when_that_is_off(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    reviewer.settings_at(cx, "check an open");
    reviewer.click(cx, "proofread-setting/check-pull-requests");
    reviewer.press(cx, "escape");
    let mut newer = pull_request();
    newer.head_sha = NEWER_HEAD_SHA;
    reviewer.github.advance(newer);
    reviewer.github.clear_received();
    let notice = |window: &Window| shows(window, "proofread-revision-notice");
    a_minute(cx, &reviewer);
    support::refocus(cx, reviewer.handle);
    a_minute(cx, &reviewer);
    assert!(!reviewer.frame(cx, notice));

    support::run_command_via(cx, reviewer.handle, "Check for a newer revision");
    reviewer.until(cx, "the newer revision", notice);
}

#[gpui_kit::test]
fn finish_review_starts_where_it_was_set_to_with_the_format_that_was_chosen(
    cx: &mut TestAppContext,
) {
    let reviewer = Reviewer::opening(cx, |root| Some(plugins_with_two_formats(root)));
    reviewer.settings_at(cx, "where Finish review starts");
    reviewer.choose(cx, "finish-on", 1);
    reviewer.frame(cx, |window| {
        assert_eq!(
            about(window, "handoff-format"),
            "From the plugin Markdown handoff."
        );
    });
    reviewer.choose(cx, "handoff-format", 1);
    reviewer.press(cx, "escape");
    reviewer.press(cx, "s");
    reviewer.until(cx, "the agent handoff", |window| {
        label_of(window, "proofread-finish-handoff-format")
            .is_some_and(|format| format.contains("Plain Markdown"))
    });
    let saved = reviewer.saved(cx);
    assert_eq!(saved["finish_on"], "handoff");
    assert!(
        saved["handoff_format"]
            .as_str()
            .is_some_and(|format| format.contains("plain")),
        "{saved}"
    );
}

#[gpui_kit::test]
fn a_format_set_after_one_was_chosen_in_the_panel_is_used(cx: &mut TestAppContext) {
    let reviewer = Reviewer::opening(cx, |root| {
        support::write_preferences(
            &root.join("state/workspace.json"),
            r#""finish_on": "handoff""#,
        );
        Some(plugins_with_two_formats(root))
    });
    let is_plain = |window: &Window| {
        label_of(window, "proofread-finish-handoff-format")
            .map(|format| format.contains("Plain Markdown"))
    };
    reviewer.press(cx, "s");
    reviewer.until(cx, "the first format", |window| {
        is_plain(window) == Some(false)
    });
    reviewer.click(cx, "proofread-finish-handoff-change-format");
    reviewer.until(cx, "the second", |window| is_plain(window) == Some(true));
    reviewer.settings_at(cx, "handoff format");
    reviewer.choose(cx, "handoff-format", 0);
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the one that was set", |window| {
        is_plain(window) == Some(false)
    });
}

#[gpui_kit::test]
fn finish_review_leaves_an_open_panel_where_the_reviewer_moved_it(cx: &mut TestAppContext) {
    let reviewer = Reviewer::preferring(cx, r#""finish_on": "handoff""#);
    reviewer.press(cx, "s");
    reviewer.until(cx, "the agent handoff", |window| {
        shows(window, "proofread-finish-handoff-format")
    });
    support::choose_finish_destination(cx, reviewer.handle, 0);
    let on_github = |window: &Window| shows(window, "proofread-finish-verdict/approve");
    assert!(reviewer.frame(cx, on_github));
    support::run_command_via(cx, reviewer.handle, "Finish review…");
    cx.run_until_parked();
    assert!(reviewer.frame(cx, on_github));
    assert!(reviewer.keyboard_is_in(cx, "proofread-finish"));
}

#[gpui_kit::test]
fn a_saved_format_whose_plugin_is_gone_is_kept_and_another_is_used(cx: &mut TestAppContext) {
    let reviewer = Reviewer::preferring(
        cx,
        r#""handoff_format": "dev.example.gone/brief", "finish_on": "handoff""#,
    );
    reviewer.settings_at(cx, "handoff format");
    reviewer.frame(cx, |window| {
        assert_eq!(
            label_of(window, "proofread-setting/handoff-format").as_deref(),
            Some("Format: dev.example.gone/brief (unavailable)")
        );
        assert_eq!(
            about(window, "handoff-format"),
            "The plugin of this format is off or missing, so Markdown is used."
        );
    });
    reviewer.press(cx, "escape");
    reviewer.press(cx, "s");
    reviewer.until(cx, "the agent handoff", |window| {
        label_of(window, "proofread-finish-handoff-format")
            .is_some_and(|format| format.contains("Markdown"))
    });
    assert_eq!(
        reviewer.saved(cx)["handoff_format"],
        "dev.example.gone/brief"
    );
}

#[gpui_kit::test]
fn the_folder_for_handoffs_is_typed_or_chosen_and_a_missing_one_is_said(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let folder = reviewer.root.path().join("handoffs");
    let missing = folder.join("later");
    std::fs::create_dir(&folder).expect("the folder");
    reviewer.press(cx, "c");
    reviewer.write(cx, "Why is this here?");
    reviewer.press(cx, "secondary-enter");
    reviewer.settings_at(cx, "folder for saved handoffs");
    let field = "proofread-setting/handoff-folder";
    let type_folder = |cx: &mut TestAppContext, path: &Path| {
        reviewer.click(cx, field);
        reviewer.press(cx, "secondary-a");
        reviewer.write(cx, path.to_str().expect("a path in words"));
    };

    type_folder(cx, &missing);
    reviewer.frame(cx, |window| {
        assert!(
            !shows(window, "proofread-setting-reset/handoff-folder"),
            "nothing is changed while it is typed"
        );
    });
    reviewer.press(cx, "enter");
    reviewer.until(cx, "what is wrong", |window| {
        about(window, "handoff-folder").starts_with(&format!(
            "There is no folder {}. Saving starts in your home folder",
            missing.display()
        ))
    });
    assert!(reviewer.frame(cx, is_open), "Enter leaves the window open");
    assert!(!missing.exists(), "it is not made unasked");

    reviewer.click(cx, "proofread-setting-choose/handoff-folder");
    assert!(cx.did_prompt_for_paths());
    let chosen = folder.clone();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![chosen])
    });
    reviewer.until(cx, "the chosen folder", |window| {
        window.find(field).value() == folder.to_str()
            && about(window, "handoff-folder") == "Where the file chooser opens."
    });

    // Leaving the field counts as entering it, and closing as leaving it. Only
    // a window that is in front tells a field that it was left.
    support::refocus(cx, reviewer.handle);
    type_folder(cx, &missing);
    reviewer.press(cx, "tab");
    reviewer.frame(cx, |window| {
        assert_ne!(window.find(field).focused(), Some(true));
    });
    assert_eq!(
        reviewer.saved(cx)["handoff_folder"].as_str(),
        missing.to_str()
    );
    type_folder(cx, &folder);
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the review", |window| !is_open(window));
    assert_eq!(
        reviewer.saved(cx)["handoff_folder"].as_str(),
        folder.to_str()
    );

    support::run_command_via(cx, reviewer.handle, "Agent handoff…");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    reviewer.until(cx, "the handoff", |window| {
        window
            .try_find("proofread-finish-handoff-copy")
            .is_some_and(|copy| copy.disabled() != Some(true))
    });
    support::save_handoff(cx, reviewer.handle);
    cx.run_until_parked();
    cx.simulate_new_path_selection(move |start| {
        assert_eq!(start, folder);
        None
    });
}

#[gpui_kit::test]
fn a_folder_that_is_made_or_removed_meanwhile_is_looked_for_again(cx: &mut TestAppContext) {
    let reviewer = Reviewer::new(cx);
    let folder = reviewer.root.path().join("later");
    let is_missing =
        |window: &Window| about(window, "handoff-folder").starts_with("There is no folder");
    reviewer.settings_at(cx, "folder for saved handoffs");
    reviewer.press(cx, "secondary-a");
    reviewer.write(cx, folder.to_str().expect("a path in words"));
    reviewer.press(cx, "enter");
    reviewer.until(cx, "that it is missing", is_missing);
    std::fs::create_dir(&folder).expect("the folder");
    support::refocus(cx, reviewer.handle);
    reviewer.until(cx, "that it is there", |window| !is_missing(window));
    std::fs::remove_dir(&folder).expect("remove it");
    reviewer.press(cx, "enter");
    reviewer.until(cx, "that it is missing again", is_missing);
}

#[gpui_kit::test]
fn a_folder_still_being_typed_is_kept_when_the_window_closes(cx: &mut TestAppContext) {
    // The folder typed here is absolute on Unix alone.
    if cfg!(windows) {
        return;
    }
    for way in ["close", "quit"] {
        let mut cx = cx.new_app();
        let reviewer = Reviewer::new(&mut cx);
        reviewer.settings_at(&mut cx, "folder for saved handoffs");
        reviewer.press(&mut cx, "secondary-a");
        reviewer.write(&mut cx, "/srv/handoffs");
        if way == "close" {
            let mut visual = VisualTestContext::from_window(reviewer.handle, &cx);
            assert!(!visual.simulate_close(), "the folder is on its way to disk");
        } else {
            cx.update_window(reviewer.handle, |_, window, cx| {
                window.press("secondary-q", cx)
            })
            .expect("quit");
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !cx.windows().is_empty() {
            assert!(std::time::Instant::now() < deadline, "{way}: still open");
            cx.run_until_parked();
        }
        assert_eq!(
            reviewer.saved(&mut cx)["handoff_folder"],
            "/srv/handoffs",
            "{way}"
        );
    }
}

#[gpui_kit::test]
fn a_managed_setting_can_be_changed_until_restart_and_undone(cx: &mut TestAppContext) {
    let reviewer = Reviewer::opening(cx, |root| {
        support::write_settings(
            &root.join("state/config/managed.json"),
            r#""managed_by": "Home Manager", "wrap_lines": false"#,
        );
        None
    });
    reviewer.settings_at(cx, "wrap long lines");
    reviewer.frame(cx, |window| {
        assert!(
            about(window, "wrap-lines")
                .ends_with("Set by Home Manager. A change here lasts until restart."),
            "{}",
            about(window, "wrap-lines")
        );
        assert!(!shows(window, "proofread-setting-reset/wrap-lines"));
    });
    reviewer.click(cx, "proofread-setting/wrap-lines");
    reviewer.frame(cx, |window| {
        assert!(
            about(window, "wrap-lines")
                .ends_with("Off in Home Manager. Your change lasts until restart.")
        );
        assert_eq!(
            label_of(window, "proofread-setting-reset/wrap-lines").as_deref(),
            Some("Undo: Wrap long lines")
        );
    });
    cx.run_until_parked();
    assert!(!reviewer.preferences().exists(), "nothing is saved");
    reviewer.click(cx, "proofread-setting-reset/wrap-lines");
    reviewer.frame(cx, |window| {
        assert_eq!(
            window.find("proofread-setting/wrap-lines").checked(),
            Some(false)
        );
        assert!(!shows(window, "proofread-setting-reset/wrap-lines"));
    });
}

#[gpui_kit::test]
fn a_change_that_cannot_be_saved_is_undone_and_said(cx: &mut TestAppContext) {
    let reviewer = Reviewer::preferring(cx, r#""wrap_lines": false"#);
    reviewer.settings_at(cx, "wrap long lines");
    std::fs::write(reviewer.preferences(), "{ not finished").expect("break the file");
    reviewer.click(cx, "proofread-setting/wrap-lines");
    reviewer.until(cx, "what went wrong", |window| {
        label_of(window, "proofread-settings-problem").is_some_and(|problem| {
            problem.contains("preferences.json") && problem.contains("The change was undone.")
        })
    });
    reviewer.frame(cx, |window| {
        assert_eq!(
            window.find("proofread-setting/wrap-lines").checked(),
            Some(false)
        );
    });
    assert_eq!(
        std::fs::read_to_string(reviewer.preferences()).expect("the file"),
        "{ not finished",
        "what someone is editing is left alone"
    );
}

#[gpui_kit::test]
fn a_zoom_that_cannot_be_saved_is_said_without_the_settings(cx: &mut TestAppContext) {
    let reviewer = Reviewer::preferring(cx, r#""wrap_lines": false"#);
    let said = "proofread-setting-not-saved";
    std::fs::write(reviewer.preferences(), "{ not finished").expect("break the file");
    reviewer.press(cx, "secondary-=");
    reviewer.until(cx, "that it was not saved", |window| {
        label_of(window, said).is_some_and(|words| words.contains("preferences.json"))
    });
    reviewer.click(cx, said);
    reviewer.frame(cx, |window| {
        assert!(is_open(window) && !shows(window, said));
        assert!(
            label_of(window, "proofread-settings-problem")
                .is_some_and(|problem| problem.contains("The change was undone."))
        );
    });
    reviewer.press(cx, "escape");
    reviewer.until(cx, "the review", |window| {
        !is_open(window) && !shows(window, said)
    });
}

#[gpui_kit::test]
fn the_settings_fit_small_windows_and_the_largest_interface(cx: &mut TestAppContext) {
    for (width, height, zoomed) in [(640., 480., false), (728., 462., false), (640., 480., true)] {
        let mut cx = cx.new_app();
        let cx = &mut cx;
        // Every row changed, with a note, and one of the fonts and the folder
        // missing.
        let reviewer = Reviewer::preferring(
            cx,
            r#""handoff_folder": "/no/such/folder/for/handoffs", "code_size": 110,
               "coverage": "automatic", "unchanged_lines": 10, "wrap_lines": false,
               "finish_on": "handoff", "check_pull_requests": false"#,
        );
        cx.simulate_window_resize(
            reviewer.handle,
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
        );
        if zoomed {
            for _ in 0..10 {
                reviewer.press(cx, "secondary-=");
            }
        }
        let case = format!("{width} by {height}, zoomed {zoomed}");
        let gear = reviewer.frame(cx, |window| window.find("proofread-settings").bounds());
        assert!(gear.right().as_f32() <= width, "{case}: {gear:?}");
        reviewer.settings_at(cx, "folder for saved handoffs");
        let pages = reviewer.frame(cx, |window| {
            window.find("proofread-settings-pages").bounds()
        });
        assert!(
            pages.left().as_f32() > 0.
                && pages.top().as_f32() > 0.
                && pages.right().as_f32() < width
                && pages.bottom().as_f32() < height,
            "{case}: {pages:?}"
        );
        // A row out of view is not drawn, so each is asked for.
        for (setting, command, control) in [
            (
                "handoff-folder",
                "folder for saved handoffs",
                "proofread-setting/handoff-folder",
            ),
            ("code-font", "code font", "proofread-setting-code-font"),
            (
                "coverage",
                "mark files Reviewed",
                "proofread-setting-coverage/manual",
            ),
            (
                "unchanged-lines",
                "unchanged lines",
                "proofread-setting/unchanged-lines",
            ),
        ] {
            reviewer.settings_at(cx, command);
            reviewer.frame(cx, |window| {
                let field = window
                    .find(format!("proofread-setting-field/{setting}"))
                    .bounds();
                assert!(
                    field.left() > pages.left() && field.right() < pages.right(),
                    "{case}, {setting}: {field:?} in {pages:?}"
                );
                let control = window.find(control).bounds();
                assert!(
                    control.top() > pages.top() && control.bottom() < pages.bottom(),
                    "{case}, {setting}: {control:?} in {pages:?}"
                );
            });
        }
    }
}
