use crate::support;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Entity, Role, TestAppContext, Window};
use proofread::{ExtensionSources, Proofread, StateStore};
use proofread_preferences::GENERATED_FILES;
use tempfile::TempDir;

const LOCK: &str = "Cargo.lock";
const API: &str = "api/client.txt";
const NOTES: &str = "docs/notes.md";
const LIB: &str = "src/lib.rs";
const GONE: &str = "yarn.lock";

const SETTING: &str = "proofread-setting-field/generated-files";

/// `count` lines, the tenth and the thirtieth said differently in `version`.
fn text(name: &str, count: usize, version: &str) -> String {
    (1..=count)
        .map(|line| match line {
            10 | 30 => format!("{name} {line} {version}\n"),
            _ => format!("{name} {line}\n"),
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
enum Scroll {
    Continuous,
    Single,
}

macro_rules! in_both_scrolls {
    ($scenario:ident) => {
        mod $scenario {
            use super::*;

            #[gpui_kit::test]
            fn one_file_at_a_time(cx: &mut TestAppContext) {
                $scenario(cx, Scroll::Single);
            }

            #[gpui_kit::test]
            fn in_one_scroll(cx: &mut TestAppContext) {
                $scenario(cx, Scroll::Continuous);
            }
        }
    };
}

fn commit(repository: &git2::Repository, branch: &str, files: &[(&str, String)]) {
    let mut index = git2::Index::new().expect("an in-memory index");
    for (path, text) in files {
        let id = repository.blob(text.as_bytes()).expect("a blob");
        index
            .add(&git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100_644,
                uid: 0,
                gid: 0,
                file_size: 0,
                id,
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })
            .expect("an entry");
    }
    let tree = index.write_tree_to(repository).expect("a tree");
    let tree = repository.find_tree(tree).expect("the tree");
    let signature =
        git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1_709_543_520, 0))
            .expect("a signature");
    let parent = |branch: &str| {
        let branch = repository.find_branch(branch, git2::BranchType::Local);
        branch.ok()?.get().peel_to_commit().ok()
    };
    let parent = parent(branch).or_else(|| parent("main"));
    let parents: Vec<&git2::Commit> = parent.iter().collect();
    let reference = format!("refs/heads/{branch}");
    let message = format!("Write {branch}");
    repository
        .commit(
            Some(&reference),
            &signature,
            &signature,
            &message,
            &tree,
            &parents,
        )
        .expect("a commit");
}

fn proposed(notes: &str) -> Vec<(&'static str, String)> {
    vec![
        (LOCK, text("lock", 40, "new")),
        (API, text("api", 40, "new")),
        (NOTES, notes.to_owned()),
        (LIB, text("lib", 40, "new")),
    ]
}

/// A review of `topic`, in a window of its own state directory.
struct Reading {
    cx: TestAppContext,
    handle: AnyWindowHandle,
    view: Entity<Proofread>,
    repository: TempDir,
    root: TempDir,
}

impl Reading {
    fn of(cx: &mut TestAppContext, scroll: Scroll, values: &str) -> Self {
        cx.executor().allow_parking();
        let root = TempDir::new().expect("a temporary state directory");
        let repository = TempDir::new().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let git = git2::Repository::init_opts(repository.path(), &options).expect("a repository");
        let before = [
            (LOCK, text("lock", 40, "old")),
            (API, text("api", 40, "old")),
            (NOTES, "Notes\n".to_owned()),
            (LIB, text("lib", 40, "old")),
            (GONE, text("yarn", 5, "old")),
        ];
        commit(&git, "main", &before);
        commit(&git, "topic", &proposed("Notes\nMore\n"));
        git.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .expect("the working tree");

        cx.update(proofread::init);
        let state = root.path().join("state/workspace.json");
        if !values.is_empty() {
            support::write_preferences(&state, values);
        }
        let sources = ExtensionSources::at(root.path().join("plugins"), root.path().join("data"));
        let store = StateStore::at(state);
        let (handle, view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
        let mut reading = Self {
            cx: cx.clone(),
            handle,
            view,
            repository,
            root,
        };
        reading.compare();
        let choice = match scroll {
            Scroll::Continuous => "proofread-files-view-continuous",
            Scroll::Single => "proofread-files-view-single",
        };
        reading.act(|window, cx| support::choose_reading(window, cx, choice));
        reading
    }

    fn compare(&mut self) {
        let path = self.repository.path().to_string_lossy().into_owned();
        self.act(|window, cx| support::run_command(window, cx, "switch repository"));
        self.act(|window, cx| {
            support::click_picker_input(window, cx);
            window.input(&path, cx);
            window.click("proofread-repository-open", cx);
        });
        self.until(support::can_compare);
        self.act(support::start_comparison);
        for id in [
            "proofread-branch-target/refs/heads/main",
            "proofread-branch-feature/refs/heads/topic",
        ] {
            self.until(|window| window.try_find(id).is_some());
            self.act(|window, cx| window.click(id, cx));
        }
        self.until(|window| {
            window.try_find("proofread-file-indicator").is_some()
                && window.try_find("proofread-branch-title").is_some()
        });
    }

    fn act<T>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        let done = self
            .cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .expect("act in the window");
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.handle, |_, window, cx| window.render_frame(cx))
                .expect("render");
        }
        done
    }

    fn until(&mut self, done: impl Fn(&Window) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            if self.act(|window, _| done(window)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("not within 30 s; it shows {:#?}", self.rows());
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
    }

    fn click(&mut self, id: &str) {
        self.act(|window, cx| window.click(id.to_owned(), cx));
    }

    fn click_named(&mut self, name: &str) {
        self.act(|window, cx| {
            let found = support::find_all_by_name(window, name);
            let target = found
                .iter()
                .find(|element| element.visible())
                .unwrap_or_else(|| panic!("{name} is on screen"));
            let at = target.bounds().center();
            window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
        });
    }

    fn label(&mut self, id: &str) -> Option<String> {
        self.act(|window, _| {
            let element = window.try_find(id.to_owned())?;
            element.label().map(str::to_owned)
        })
    }

    /// Whether the file's heading stands alone. It must be on screen.
    fn is_closed(&mut self, path: &str) -> bool {
        let (opens, closes) = (format!("Expand {path}"), format!("Collapse {path}"));
        self.act(|window, _| {
            let sees = |name: &str| {
                let found = support::find_all_by_name(window, name);
                found.iter().any(|element| element.visible())
            };
            assert!(sees(&opens) != sees(&closes), "the heading of {path}");
            sees(&opens)
        })
    }

    fn rows(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = window.find_all_by_role(Role::ListItem).into_iter();
            rows.filter_map(|row| row.label().map(str::to_owned))
                .collect()
        })
    }

    fn path(&mut self) -> Option<String> {
        self.act(|window, _| support::read_path(window))
    }

    /// Through the file list, where a row's words begin with what happened.
    fn go_to(&mut self, path: &str) {
        self.click_row(path);
        assert_eq!(self.path().as_deref(), Some(path));
    }

    fn click_row(&mut self, path: &str) {
        self.act(|window, cx| {
            let rows = window.find_all_by_role(Role::ListItem).into_iter();
            let row = rows
                .filter(|row| row.visible() && row.selected().is_some())
                .find(|row| row.label().is_some_and(|label| label.contains(path)))
                .unwrap_or_else(|| panic!("a row for {path}"));
            let at = row.bounds().center();
            window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
        });
    }

    /// The branch moves on, in another file, and the review follows it.
    fn update(&mut self) {
        self.update_to(&proposed("Notes\nMore\nAnd more\n"));
    }

    fn update_to(&mut self, files: &[(&str, String)]) {
        let git = git2::Repository::open(self.repository.path()).expect("the repository");
        commit(&git, "topic", files);
        self.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(6));
        self.until(|window| window.try_find("proofread-revision-update").is_some());
        self.click("proofread-revision-update");
        self.until(|window| window.try_find("proofread-revision-update").is_none());
    }

    fn set_patterns(&mut self, lines: &[&str]) {
        let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        let view = self.view.clone();
        self.act(|_, cx| {
            let preferences = view.read(cx).preferences().clone();
            preferences.update(cx, |it, cx| it.set(&GENERATED_FILES, &lines, cx));
        });
    }

    fn write_finding(&mut self, words: &str) {
        self.press("shift-c");
        self.act(|window, cx| window.input(words, cx));
        self.press("secondary-enter");
    }

    fn open_setting(&mut self) {
        self.press("secondary-k");
        self.act(|window, cx| window.input("Settings: generated files", cx));
        self.press("enter");
        self.until(|window| window.try_find(SETTING).is_some());
    }

    fn about_setting(&mut self) -> String {
        self.act(|window, _| {
            let row = window.find(SETTING);
            let about = row.description().unwrap_or_default();
            let problem = window.try_find("proofread-setting-problem/generated-files");
            let problem = problem.and_then(|it| it.label().map(str::to_owned));
            format!("{about} {}", problem.unwrap_or_default())
        })
    }

    fn saved(&self, file: &str) -> serde_json::Value {
        let file = self.root.path().join("state/config").join(file);
        let text = std::fs::read_to_string(file).unwrap_or_else(|_| "{}".to_owned());
        serde_json::from_str(&text).expect("a document")
    }
}

fn a_generated_file_starts_closed_says_so_and_still_counts(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let mut reading = Reading::of(cx, scroll, "");
    reading.go_to(LOCK);
    assert!(reading.is_closed(LOCK), "{scroll:?}");
    let said = format!("proofread-file-generated/{LOCK}");
    assert_eq!(reading.label(&said).as_deref(), Some("Generated file"));
    let rows = reading.rows();
    for row in [
        "Modified: Cargo.lock",
        "Modified: api/client.txt",
        "Deleted: yarn.lock",
    ] {
        assert!(rows.iter().any(|it| it == row), "{row} in {rows:#?}");
    }
    reading.go_to(LIB);
    assert!(!reading.is_closed(LIB));
    assert_eq!(
        reading.label(&format!("proofread-file-generated/{LIB}")),
        None
    );
    reading.go_to(GONE);
    assert!(reading.is_closed(GONE), "a deleted file by its old name");

    reading.go_to(LOCK);
    reading.press("r");
    assert_eq!(
        reading.label("proofread-files-coverage").as_deref(),
        Some("1 of 5 reviewed · 1 by you")
    );
    assert_eq!(reading.path().as_deref(), Some(GONE), "the next file");
    reading.press("[");
    assert_eq!(reading.path().as_deref(), Some(LOCK));
    reading.press("u");
    assert_eq!(
        reading.label("proofread-files-coverage").as_deref(),
        Some("0 of 5 reviewed")
    );
    assert!(reading.is_closed(LOCK), "without its mark as it was before");
    reading.press("]");
    assert_eq!(reading.path().as_deref(), Some(GONE));
}
in_both_scrolls!(a_generated_file_starts_closed_says_so_and_still_counts);

fn a_generated_file_opened_by_hand_stays_open_after_an_update(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let mut reading = Reading::of(cx, scroll, "");
    reading.go_to(GONE);
    assert!(reading.is_closed(GONE));
    reading.go_to(LOCK);
    reading.click_named(&format!("Expand {LOCK}"));
    assert!(!reading.is_closed(LOCK), "{scroll:?}");

    reading.update();
    reading.go_to(LOCK);
    assert!(!reading.is_closed(LOCK), "as the reviewer left it");
    reading.go_to(GONE);
    assert!(reading.is_closed(GONE), "never opened");

    // Its mark closes it as any file, and taking that off opens it again.
    reading.go_to(LOCK);
    reading.press("r");
    reading.go_to(LOCK);
    assert!(reading.is_closed(LOCK));
    reading.press("u");
    assert!(!reading.is_closed(LOCK));
    reading.click_named(&format!("Collapse {LOCK}"));
    assert!(reading.is_closed(LOCK), "closed by hand");
}
in_both_scrolls!(a_generated_file_opened_by_hand_stays_open_after_an_update);

fn going_to_something_in_a_generated_file_opens_it(cx: &mut TestAppContext, scroll: Scroll) {
    let mut reading = Reading::of(cx, scroll, "");
    reading.go_to(LOCK);
    reading.press("n");
    assert_eq!(reading.path().as_deref(), Some(LOCK));
    assert!(!reading.is_closed(LOCK), "the next change is in it");
    let at = reading.act(|window, _| support::change_indicator(window));
    assert!(
        at.as_deref().is_some_and(|at| at.contains("1 of 2")),
        "{at:?}"
    );

    reading.go_to(GONE);
    reading.write_finding("Why is this gone?");
    reading.click_named(&format!("Collapse {GONE}"));
    assert!(reading.is_closed(GONE));
    let said = format!("proofread-file-findings/{GONE}");
    assert_eq!(
        reading.label(&said).as_deref(),
        Some("1 finding in this file, folded away with it")
    );
    reading.go_to(LOCK);
    reading.act(|window, cx| support::open_list_tab(window, cx, 1));
    reading.click("proofread-finding-row/finding-1");
    assert!(!reading.is_closed(GONE), "for the finding");
    assert!(
        reading
            .label(&format!("proofread-file-generated/{GONE}"))
            .is_some(),
        "it still says what it is"
    );
}
in_both_scrolls!(going_to_something_in_a_generated_file_opens_it);

fn a_generated_file_entered_with_the_keyboard_is_open_as_one_opened_by_hand(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let mut reading = Reading::of(cx, scroll, "");
    reading.go_to(LOCK);
    assert!(reading.is_closed(LOCK));
    reading.press("enter");
    reading.press("down");
    assert!(!reading.is_closed(LOCK), "for the line in it");
    reading.press("r");
    reading.go_to(LOCK);
    assert!(reading.is_closed(LOCK), "its mark closes it as any file");
    reading.press("u");
    assert!(!reading.is_closed(LOCK));

    reading.update();
    reading.go_to(LOCK);
    assert!(!reading.is_closed(LOCK), "as the reviewer left it");
    reading.go_to(GONE);
    assert!(reading.is_closed(GONE), "never entered");
}
in_both_scrolls!(a_generated_file_entered_with_the_keyboard_is_open_as_one_opened_by_hand);

fn the_next_change_after_an_update_is_the_first_of_a_closed_file(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let mut reading = Reading::of(cx, scroll, "");
    reading.go_to(LOCK);
    reading.update();
    assert_eq!(reading.path().as_deref(), Some(LOCK));
    assert!(reading.is_closed(LOCK));
    reading.press("n");
    assert_eq!(reading.path().as_deref(), Some(LOCK));
    assert!(!reading.is_closed(LOCK));
    let at = reading.act(|window, _| support::change_indicator(window));
    assert!(
        at.as_deref().is_some_and(|at| at.contains("1 of 2")),
        "{at:?}"
    );
}
in_both_scrolls!(the_next_change_after_an_update_is_the_first_of_a_closed_file);

fn a_generated_file_without_a_text_diff_says_so_too(cx: &mut TestAppContext, scroll: Scroll) {
    const BINARY: &str = "bun.lockb";
    let mut reading = Reading::of(cx, scroll, "");
    let mut files = proposed("Notes\nMore\n");
    files.push((BINARY, "\0\u{1}\0".repeat(20)));
    reading.update_to(&files);
    reading.click_row(BINARY);
    let is_alone = reading.act(|window, _| window.try_find("proofread-selected-no-text").is_some());
    assert_eq!(is_alone, matches!(scroll, Scroll::Single));
    let said = format!("proofread-file-generated/{BINARY}");
    assert_eq!(reading.label(&said).as_deref(), Some("Generated file"));
}
in_both_scrolls!(a_generated_file_without_a_text_diff_says_so_too);

fn a_generated_file_passed_by_is_not_marked_automatically(cx: &mut TestAppContext, scroll: Scroll) {
    let mut reading = Reading::of(cx, scroll, r#""coverage": "automatic""#);
    reading.go_to(GONE);
    reading.go_to(NOTES);
    reading.go_to(GONE);
    reading.press("[");
    reading.go_to(LOCK);
    reading.go_to(LIB);
    let rows = reading.rows();
    for path in [LOCK, GONE] {
        let row = rows.iter().find(|row| row.contains(path)).expect("its row");
        assert!(!row.contains("reviewed"), "{scroll:?}: {row}");
    }
    let notes = rows
        .iter()
        .find(|row| row.contains(NOTES))
        .expect("its row");
    assert!(notes.contains("reviewed automatically"), "{notes}");
}
in_both_scrolls!(a_generated_file_passed_by_is_not_marked_automatically);

fn another_list_changes_the_open_review_and_leaves_what_was_opened(
    cx: &mut TestAppContext,
    scroll: Scroll,
) {
    let mut reading = Reading::of(cx, scroll, "");
    reading.go_to(LOCK);
    reading.click_named(&format!("Expand {LOCK}"));
    reading.go_to(LIB);
    let top = |reading: &mut Reading| {
        reading.act(|window, _| {
            window
                .find(format!("proofread-file-path/{LIB}"))
                .bounds()
                .top()
        })
    };
    let before = top(&mut reading);
    reading.set_patterns(&["api/", "*.lock"]);
    assert_eq!(reading.path().as_deref(), Some(LIB));
    assert_eq!(top(&mut reading), before, "what is read stays put");
    reading.go_to(API);
    assert!(reading.is_closed(API), "at once");
    reading.go_to(LOCK);
    assert!(!reading.is_closed(LOCK), "opened by hand");
    reading.set_patterns(&["api/", "!api/client.*", "!yarn.lock"]);
    reading.go_to(API);
    assert!(!reading.is_closed(API));
    reading.go_to(GONE);
    assert!(!reading.is_closed(GONE), "also against the built-in names");
}
in_both_scrolls!(another_list_changes_the_open_review_and_leaves_what_was_opened);

const FIELD: &str = "proofread-setting/generated-files";

#[gpui_kit::test]
fn patterns_are_typed_a_line_each_and_one_that_cannot_be_used_is_refused_with_its_line(
    cx: &mut TestAppContext,
) {
    let mut reading = Reading::of(cx, Scroll::Continuous, "");
    reading.go_to(API);
    reading.open_setting();
    reading.act(|window, cx| {
        window.click(FIELD, cx);
        window.input("# ours", cx);
        window.press("enter", cx);
        window.input("a//b", cx);
    });
    reading.press("secondary-enter");
    let about = reading.about_setting();
    assert!(
        about.contains("What is typed does not count. Line 2 has two / in a row."),
        "{about}"
    );
    assert_eq!(
        reading.saved("preferences.json")["generated_files"],
        serde_json::Value::Null
    );
    for _ in 0..4 {
        reading.press("backspace");
    }
    assert!(
        !reading.about_setting().contains("does not count"),
        "typing on clears it"
    );
    reading.act(|window, cx| window.input("api/", cx));
    reading.press("secondary-enter");
    assert_eq!(
        reading.saved("preferences.json")["generated_files"],
        serde_json::json!(["# ours", "api/"])
    );
    let typed = |reading: &mut Reading| {
        reading.act(|window, _| {
            let fields = window.find_all_by_label("Generated files");
            fields
                .iter()
                .find_map(|field| field.value().map(str::to_owned))
        })
    };
    assert_eq!(typed(&mut reading).as_deref(), Some("# ours\napi/"));
    reading.press("tab");
    assert_eq!(typed(&mut reading).as_deref(), Some("# ours\napi/"));
    reading.press("escape");
    assert!(reading.is_closed(API));

    reading.open_setting();
    reading.act(|window, cx| {
        window.click(FIELD, cx);
        window.press("secondary-a", cx);
        window.press("backspace", cx);
    });
    reading.press("escape");
    reading.until(|window| window.try_find(SETTING).is_none());
    assert_eq!(
        reading.saved("preferences.json")["generated_files"],
        serde_json::Value::Null,
        "what is typed counts when the settings close"
    );
    reading.go_to(API);
    assert!(!reading.is_closed(API));
}

#[gpui_kit::test]
fn a_bad_line_in_a_file_is_named_and_the_others_count(cx: &mut TestAppContext) {
    let mut reading = Reading::of(
        cx,
        Scroll::Continuous,
        r#""generated_files": ["//", "api/"]"#,
    );
    reading.go_to(API);
    assert!(reading.is_closed(API));
    reading.open_setting();
    let about = reading.about_setting();
    assert!(about.contains("Line 1 has two / in a row."), "{about}");
    assert!(about.contains("The other lines count."), "{about}");
}

#[gpui_kit::test]
fn a_managed_list_replaces_the_persons_own(cx: &mut TestAppContext) {
    let mut reading = Reading::of(cx, Scroll::Continuous, r#""generated_files": ["docs/"]"#);
    reading.go_to(NOTES);
    assert!(reading.is_closed(NOTES));
    let managed = reading.root.path().join("state/config/managed.json");
    support::write_settings(
        &managed,
        r#""managed_by": "Home Manager", "generated_files": ["api/"]"#,
    );
    let handle = reading.handle;
    support::refocus(&mut reading.cx, handle);
    reading.go_to(API);
    assert!(reading.is_closed(API));
    reading.go_to(NOTES);
    assert!(!reading.is_closed(NOTES));
    reading.open_setting();
    let about = reading.about_setting();
    assert!(about.contains("Set by Home Manager"), "{about}");

    reading.set_patterns(&["src/"]);
    reading.press("escape");
    reading.press("secondary-k");
    reading.act(|window, cx| window.input("Settings: Home Manager", cx));
    reading.press("enter");
    let row = "proofread-managed-row/generated-files";
    reading.until(|window| window.try_find(row).is_some());
    assert_eq!(
        reading.label(row).as_deref(),
        Some("Generated files. 1 pattern in Home Manager, src/ added, api/ left out now")
    );
    assert_eq!(
        reading.saved("preferences.json")["generated_files"],
        serde_json::json!(["docs/"])
    );
}

#[gpui_kit::test]
fn the_field_fits_the_smallest_window_and_the_largest_interface(cx: &mut TestAppContext) {
    let mut reading = Reading::of(cx, Scroll::Continuous, "");
    let size = reading.cx.update(|cx| proofread::min_window_size(cx));
    let handle = reading.handle;
    reading.cx.simulate_window_resize(handle, size);
    for zooms in [0, 10] {
        for _ in 0..zooms {
            reading.press("secondary-=");
        }
        reading.open_setting();
        reading.act(|window, _| {
            let pages = window.find("proofread-settings-pages").bounds();
            let field = window.find(FIELD).bounds();
            assert!(
                field.left() >= pages.left() && field.right() <= pages.right(),
                "{field:?} in {pages:?}"
            );
        });
        reading.press("escape");
    }
}
