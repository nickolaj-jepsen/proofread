//! Opening the file being read in an editor, which here is a stand-in that
//! notes what it was given. The `PATH` holds nothing else, so no editor of the
//! person who runs the tests is started.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, Window};
use proofread::{ExtensionSources, RemoteLocation, RepositoryLocation, StateStore};
use proofread_github_standin::GitHub;
use proofread_remote_client::{Alias, Channel, Connector};

use crate::support;
use crate::support::plugins::{bundled_plugins, pull_request};

const NOTE: &str = "proofread-editor-note";
const BUTTON: &str = "proofread-open-in-editor";

/// Only what a shell does itself: there is no other program on its `PATH`.
const STAND_IN: &str = "#!/bin/sh\n\
    printf '%s\\0' \"$0\" \"$@\" > \"$STAND_IN/arguments\"\n\
    export -p > \"$STAND_IN/environment\"\n\
    : > \"$STAND_IN/done\"\n";

fn text(changed: &str) -> String {
    let lines = (1..=30).map(|number| match number {
        20 => changed.to_owned(),
        _ => format!("line {number}"),
    });
    lines.collect::<Vec<_>>().join("\n") + "\n"
}

struct Reader {
    root: tempfile::TempDir,
    handle: AnyWindowHandle,
}

struct Setup {
    root: tempfile::TempDir,
    repository: git2::Repository,
}

impl Setup {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("a temporary directory");
        for directory in ["work", "bin", "said", "empty"] {
            std::fs::create_dir(root.path().join(directory)).expect("a directory");
        }
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(root.path().join("work"), &options)
            .expect("a new repository");
        let setup = Self { root, repository };
        setup.program("code", STAND_IN);
        setup
    }

    fn file(&self, path: &str) -> PathBuf {
        let work = self.root.path().join("work");
        work.canonicalize().expect("the checkout").join(path)
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.file(path), text).expect("a file");
    }

    fn program(&self, name: &str, text: &str) -> PathBuf {
        let file = self.root.path().join("bin").join(name);
        std::fs::write(&file, text).expect("a program");
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).expect("executable");
        file
    }

    /// The whole checkout as it is now.
    fn commit(&self, message: &str) {
        let mut index = self.repository.index().expect("an index");
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .expect("stage");
        index.update_all(["*"], None).expect("stage what is gone");
        index.write().expect("write the index");
        let tree = index.write_tree().expect("a tree");
        let tree = self.repository.find_tree(tree).expect("the tree");
        let author =
            git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1_700_000_000, 0))
                .expect("a signature");
        let parent = self.repository.head().ok();
        let parent = parent.map(|head| head.peel_to_commit().expect("a commit"));
        self.repository
            .commit(
                Some("HEAD"),
                &author,
                &author,
                message,
                &tree,
                &parent.iter().collect::<Vec<_>>(),
            )
            .expect("commit");
    }

    /// One commit that writes these files, over one that had them otherwise.
    fn changing(self, paths: &[&str]) -> Self {
        for path in paths {
            self.write(path, &text("old"));
        }
        self.commit("Begin");
        for path in paths {
            self.write(path, &text("new"));
        }
        self.commit("Change");
        self
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state/workspace.json")
    }

    fn sources(&self) -> ExtensionSources {
        let root = self.root.path();
        ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(root.join("empty"))
    }

    /// What the package's wrapper would have made of a session.
    fn set_environment(&self, cx: &mut TestAppContext) {
        let root = self.root.path();
        let environment: BTreeMap<OsString, OsString> = [
            ("PATH", root.join("bin").into_os_string()),
            ("HOME", root.into()),
            ("STAND_IN", root.join("said").into()),
            ("LD_LIBRARY_PATH", "/nix/store/x/lib:/own".into()),
            ("PROOFREAD_SESSION_LD_LIBRARY_PATH", "=/own".into()),
            ("FONTCONFIG_FILE", "/nix/store/x/fonts.conf".into()),
            ("PROOFREAD_SESSION_FONTCONFIG_FILE", "".into()),
        ]
        .map(|(name, value)| (name.into(), value))
        .into();
        cx.update(|cx| proofread::set_environment(environment, cx));
    }

    fn open(self, cx: &mut TestAppContext, preferences: &str) -> Reader {
        cx.executor().allow_parking();
        cx.update(proofread::init);
        self.set_environment(cx);
        if !preferences.is_empty() {
            support::write_preferences(&self.state(), preferences);
        }
        let store = StateStore::at(self.state());
        let entry = support::Entry::Repository(self.sources(), Some(store), self.file(""));
        let (handle, _) = support::open_app(cx, entry);
        let reader = Reader {
            root: self.root,
            handle,
        };
        reader.until(cx, "the newest commit", |window| {
            window.try_find("proofread-file-indicator").is_some()
        });
        reader
    }
}

fn label(window: &Window, id: &str) -> Option<String> {
    let found = window.try_find(id.to_owned())?;
    found.label().map(str::to_owned)
}

impl Reader {
    fn file(&self, path: &str) -> PathBuf {
        let work = self.root.path().join("work");
        work.canonicalize().expect("the checkout").join(path)
    }

    fn until(&self, cx: &mut TestAppContext, what: &str, done: impl FnMut(&Window) -> bool) {
        let within = std::time::Duration::from_secs(30);
        if !support::settle_within(cx, self.handle, within, done) {
            let seen = self.frame(cx, |window| {
                let elements = window.elements().into_iter();
                elements
                    .filter(|element| element.visible())
                    .filter_map(|element| support::name(&element).map(str::to_owned))
                    .collect::<Vec<_>>()
            });
            panic!("{what} did not come; the window shows {seen:#?}");
        }
    }

    fn frame<T>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Window) -> T) -> T {
        cx.run_until_parked();
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            read(window)
        })
        .expect("render")
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| window.press(key, cx))
            .expect("press");
        self.frame(cx, |_| ());
    }

    fn run(&self, cx: &mut TestAppContext, command: &str) {
        support::run_command_via(cx, self.handle, command);
        self.frame(cx, |_| ());
    }

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id.to_owned(), cx);
        })
        .expect("click");
        self.frame(cx, |_| ());
    }

    /// What the stand-in was given, as soon as it was started.
    fn started(&self, cx: &mut TestAppContext) -> Vec<String> {
        let said = self.root.path().join("said");
        support::wait_for_file(cx, &said.join("done"));
        assert!(
            said.join("done").exists(),
            "it was started; {:?} is said",
            self.frame(cx, |window| label(window, NOTE))
        );
        let given = std::fs::read_to_string(said.join("arguments")).expect("its arguments");
        std::fs::remove_file(said.join("done")).expect("ready for the next one");
        let mut given = given.split_terminator('\0').map(str::to_owned);
        let program = given.next().expect("its own name");
        assert!(program.starts_with(self.root.path().to_str().expect("text")));
        self.frame(cx, |_| ());
        given.collect()
    }

    fn opens(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.press(cx, "secondary-shift-e");
        self.started(cx)
    }

    /// Presses the key, and reads why nothing was opened.
    fn refuses(&self, cx: &mut TestAppContext) -> String {
        self.press(cx, "secondary-shift-e");
        self.until(cx, "the reason", |window| label(window, NOTE).is_some());
        assert!(!self.root.path().join("said/done").exists());
        self.frame(cx, |window| label(window, NOTE)).expect("it")
    }

    fn command(&self, cx: &mut TestAppContext) -> String {
        // Looked for as the palette opens.
        let mut read = || {
            cx.update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                support::command_label(window, cx, "Open the file in your", "open-in-editor")
            })
            .expect("the palette")
            .expect("the command")
        };
        read();
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut read = || {
            cx.run_until_parked();
            cx.update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                support::command_label(window, cx, "Open the file in your", "open-in-editor")
            })
            .expect("the palette")
            .expect("the command")
        };
        read()
    }

    fn go_to(&self, cx: &mut TestAppContext, position: usize) {
        for _ in 0..40 {
            let at = self.frame(cx, |window| label(window, "proofread-file-indicator"));
            let at = at
                .as_deref()
                .and_then(|at| at.split(' ').nth(1)?.parse().ok());
            match at.map(|at: usize| at.cmp(&position)) {
                Some(std::cmp::Ordering::Equal) => return,
                Some(std::cmp::Ordering::Greater) => self.run(cx, "Previous file"),
                _ => self.run(cx, "Next file"),
            }
        }
        panic!("file {position} was not reached");
    }
}

#[gpui_kit::test]
fn the_file_opens_at_its_first_change_or_at_the_selected_line(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a b.txt"]);
    let reader = setup.open(cx, r#""editor": "vscode""#);
    let file = reader.file("a b.txt");
    let at = |line: usize| vec!["--goto".to_owned(), format!("{}:{line}", file.display())];
    assert_eq!(reader.opens(cx), at(20));

    let environment = std::fs::read_to_string(reader.root.path().join("said/environment"))
        .expect("its environment");
    assert!(environment.contains("LD_LIBRARY_PATH='/own'") || environment.contains("\"/own\""));
    for foreign in ["FONTCONFIG_FILE", "PROOFREAD_SESSION", "/nix/store/x"] {
        assert!(!environment.contains(foreign), "{foreign}: {environment}");
    }
    assert_eq!(reader.frame(cx, |window| label(window, NOTE)), None);

    // The command puts the keyboard in the diff. Between the new line 20 and
    // line 19 stands the removed line 20.
    reader.run(cx, "Select the next line");
    let opened = ["down", "down", "up", "up", "up"].map(|key| {
        reader.press(cx, key);
        reader.opens(cx)
    });
    assert_eq!(opened, [20, 21, 20, 20, 19].map(at));

    // Neither takes the line that is selected from under the reviewer.
    reader.until(cx, "the button", |window| window.try_find(BUTTON).is_some());
    reader.click(cx, BUTTON);
    assert_eq!(reader.started(cx), at(19));
    support::run_command_via(cx, reader.handle, "Open the file in your editor");
    assert_eq!(reader.started(cx), at(19));
}

/// Line 10 replaced, 60 lines taken out from line 30 on, line 110 replaced, and
/// 80 lines added below line 120.
fn long(is_new: bool) -> String {
    let mut lines = Vec::new();
    for number in 1..=120 {
        match number {
            10 | 110 if is_new => lines.push(format!("new {number}")),
            30..90 if is_new => {}
            30..90 => lines.push(format!("gone {number}")),
            _ => lines.push(format!("line {number}")),
        }
    }
    if is_new {
        lines.extend((1..=80).map(|number| format!("added {number}")));
    }
    lines.join("\n") + "\n"
}

fn sees(window: &Window, text: &str) -> bool {
    let found = support::find_all_by_name(window, text);
    found.iter().any(|element| element.visible())
}

impl Reader {
    /// Reads on until `done`.
    fn scroll_until(&self, cx: &mut TestAppContext, what: &str, done: impl Fn(&Window) -> bool) {
        for _ in 0..200 {
            if self.frame(cx, |window| done(window)) {
                return;
            }
            let step = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-40.));
            cx.update_window(self.handle, |_, window, cx| {
                window.scroll("diff-body", gpui_kit::ScrollDelta::Pixels(step), cx);
            })
            .expect("scroll");
            for _ in 0..3 {
                self.frame(cx, |_| ());
            }
        }
        panic!("{what} was not reached");
    }

    /// Of a line put above `a.txt`.
    fn review_uncommitted(&self, cx: &mut TestAppContext) {
        std::fs::write(self.file("a.txt"), format!("above\n{}", text("new"))).expect("change it");
        support::refocus(cx, self.handle);
        self.until(cx, "the uncommitted changes", |window| {
            let rows = window.elements().into_iter();
            let mut names = rows.filter_map(|row| support::name(&row).map(str::to_owned));
            names.any(|name| name.starts_with("Uncommitted changes"))
        });
        self.run(cx, "Review uncommitted changes");
        self.until(cx, "the review", |window| sees(window, "above"));
    }

    /// Where the stand-in for Visual Studio Code was to open which file.
    fn opens_at(&self, cx: &mut TestAppContext) -> (String, usize) {
        let given = self.opens(cx);
        let place = given.get(1).expect("a place").clone();
        let (file, line) = place.rsplit_once(':').expect("a line");
        let name = Path::new(file).file_name().expect("a name");
        let name = name.to_string_lossy().into_owned();
        (name, line.parse().expect("a number"))
    }
}

#[gpui_kit::test]
fn the_file_opens_at_the_first_change_in_view(cx: &mut TestAppContext) {
    let setup = Setup::new();
    let write = |is_new| {
        setup.write("a.txt", &long(is_new));
        setup.write("b.txt", &text(if is_new { "new" } else { "old" }));
    };
    write(false);
    setup.commit("Begin");
    write(true);
    setup.commit("Change");
    let reader = setup.open(cx, r#""editor": "vscode""#);
    let switch_files = "Switch between every file in one scroll and one file at a time";
    let switch_layout = "Switch the diff between unified and split";
    for (index, switch) in [
        None,
        Some(switch_layout),
        Some(switch_files),
        Some(switch_layout),
    ]
    .into_iter()
    .enumerate()
    {
        reader.go_to(cx, 2);
        if let Some(switch) = switch {
            reader.run(cx, switch);
        }
        reader.go_to(cx, 1);
        let at = |line: usize| ("a.txt".to_owned(), line);
        assert_eq!(reader.opens_at(cx), at(10), "round {index}");

        // The removed lines fill the top, and what follows them is in view.
        reader.scroll_until(cx, "the end of the removed lines", |window| {
            sees(window, "line 91") && sees(window, "gone 80") && !sees(window, "new 10")
        });
        let (file, line) = reader.opens_at(cx);
        assert_eq!(file, "a.txt");
        assert!([29, 30].contains(&line), "round {index}: {line}");

        reader.scroll_until(cx, "the next change", |window| {
            sees(window, "new 110") && !sees(window, "gone 89") && !sees(window, "line 90")
        });
        assert_eq!(reader.opens_at(cx), at(50), "round {index}");

        reader.scroll_until(cx, "the added lines", |window| {
            sees(window, "added 30") && !sees(window, "new 110") && !sees(window, "added 1")
        });
        let (_, line) = reader.opens_at(cx);
        let first = line - 60;
        let is_in_view = reader.frame(cx, |window| sees(window, &format!("added {first}")));
        assert!(
            is_in_view && (2..30).contains(&first),
            "round {index}: {first}"
        );
        if index < 2 {
            reader.scroll_until(cx, "the next file", |window| {
                label(window, "proofread-file-indicator").is_some_and(|at| at.starts_with("File 2"))
            });
        } else {
            reader.go_to(cx, 2);
        }
        assert_eq!(
            reader.opens_at(cx),
            ("b.txt".to_owned(), 20),
            "round {index}"
        );
    }
}

#[gpui_kit::test]
fn a_line_no_longer_selected_counts_until_the_view_leaves_it(cx: &mut TestAppContext) {
    let setup = Setup::new();
    setup.write("a.txt", &long(false));
    setup.commit("Begin");
    setup.write("a.txt", &long(true));
    setup.commit("Change");
    let reader = setup.open(cx, r#""editor": "vscode""#);
    reader.run(cx, "Select the next line");
    for _ in 0..3 {
        reader.press(cx, "down");
    }
    let (_, selected) = reader.opens_at(cx);
    assert!(selected > 10, "{selected}");
    // The palette takes the selection from the diff.
    reader.command(cx);
    assert_eq!(reader.opens_at(cx).1, selected);
    reader.command(cx);
    reader.scroll_until(cx, "the next change", |window| {
        sees(window, "new 110") && !sees(window, "line 90")
    });
    assert_eq!(reader.opens_at(cx).1, 50);
}

#[gpui_kit::test]
fn uncommitted_changes_open_at_their_line_also_after_an_update(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, r#""editor": "vscode""#);
    let path = reader.file("a.txt");
    reader.review_uncommitted(cx);
    assert_eq!(reader.opens_at(cx).1, 1);
    let changed = text("newer").replace("line 25\n", "");
    std::fs::write(&path, changed).expect("change it again");
    support::refocus(cx, reader.handle);
    reader.run(cx, "update review");
    reader.until(cx, "the update", |window| sees(window, "newer"));
    assert_eq!(reader.opens_at(cx).1, 20);
    assert_eq!(reader.frame(cx, |window| label(window, NOTE)), None);
}

#[gpui_kit::test]
fn a_deleted_file_that_is_still_there_opens_at_the_old_line(cx: &mut TestAppContext) {
    let setup = Setup::new();
    setup.write("a.txt", &text("old"));
    setup.write("other.txt", "other\n");
    setup.commit("Begin");
    std::fs::remove_file(setup.file("a.txt")).expect("delete it");
    setup.commit("Delete");
    setup.write("a.txt", &format!("above\n{}", text("old")));
    let reader = setup.open(cx, r#""editor": "vscode""#);
    assert_eq!(reader.opens_at(cx), ("a.txt".to_owned(), 2));
    reader.until(cx, "what is said", |window| {
        label(window, NOTE).as_deref()
            == Some("The changes delete a.txt, but it is still on disk. Opened it at line 2.")
    });
    reader.run(cx, "Select the next line");
    for _ in 0..4 {
        reader.press(cx, "down");
    }
    let (_, line) = reader.opens_at(cx);
    assert!(line > 4, "{line}");
}

#[gpui_kit::test]
fn a_workspace_is_not_given_to_an_editor_that_opens_what_it_lists(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt", "dev.code-workspace"]);
    symlink("dev.code-workspace", setup.file("plain.txt")).expect("a link");
    let reader = setup.open(cx, r#""editor": "vscode""#);
    reader.go_to(cx, 2);
    let why = "dev.code-workspace is not opened: Visual Studio Code would open the folders";
    assert!(reader.refuses(cx).contains(why));
    assert!(reader.command(cx).contains(why));
    reader.until(cx, "the button to say it", |window| {
        let button = window.find(BUTTON.to_owned());
        button.disabled() == Some(true)
            && button
                .description()
                .is_some_and(|about| about.contains(why))
    });
    // Another editor opens it as a text.
    support::write_preferences(
        &reader.root.path().join("state/workspace.json"),
        r#""editor": "command", "editor_command": "code2 {file}""#,
    );
    let program = reader.root.path().join("bin/code2");
    std::fs::copy(reader.root.path().join("bin/code"), &program).expect("a program");
    support::refocus(cx, reader.handle);
    reader.until(cx, "the button", |window| {
        window.find(BUTTON.to_owned()).disabled() != Some(true)
    });
    let file = reader.file("dev.code-workspace").display().to_string();
    assert_eq!(reader.opens(cx), [file]);
}

#[gpui_kit::test]
fn each_file_is_opened_and_what_is_said_of_it_stays_with_it(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt", "b.txt"]);
    setup.program(
        "each",
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$STAND_IN/all\"\n",
    );
    setup.write("a.txt", "other\n");
    let reader = setup.open(
        cx,
        r#""editor": "command", "editor_command": "each {file}""#,
    );
    reader.go_to(cx, 1);
    reader.run(cx, "Select the next line");
    reader.frame(cx, |_| ());
    // The second follows before anything of the first was done.
    cx.update_window(reader.handle, |_, window, cx| {
        window.press("secondary-shift-e", cx);
        window.press("]", cx);
        window.press("secondary-shift-e", cx);
    })
    .expect("press");
    let all = reader.root.path().join("said/all");
    let files = ["a.txt", "b.txt"].map(|name| reader.file(name).display().to_string());
    reader.until(cx, "both files", |_| {
        let given = std::fs::read_to_string(&all).unwrap_or_default();
        files
            .iter()
            .all(|file| given.lines().any(|line| line == file))
    });
    let at = |window: &Window| label(window, "proofread-file-indicator");
    let at = reader.frame(cx, at).expect("a file");
    assert!(at.starts_with("File 2"), "{at}");
    assert_eq!(reader.frame(cx, |window| label(window, NOTE)), None);
    reader.run(cx, "Previous file");
    reader.until(cx, "what is said of it", |window| {
        label(window, NOTE).is_some_and(|label| label.starts_with("a.txt on disk differs"))
    });
}

#[gpui_kit::test]
fn the_reason_is_said_where_the_diff_is_not_on_screen(cx: &mut TestAppContext) {
    let in_view = |window: &Window| {
        let note = window.try_find(NOTE)?;
        let is_wide = note.bounds().size.width > gpui_kit::px(200.);
        (note.visible() && is_wide).then(|| note.label().map(str::to_owned))?
    };
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, r#""editor": "vscode""#);
    reader.review_uncommitted(cx);
    std::fs::remove_file(reader.file("a.txt")).expect("delete it");
    let small = gpui_kit::size(gpui_kit::px(728.), gpui_kit::px(462.));
    cx.simulate_window_resize(reader.handle, small);
    assert!(reader.command(cx).contains("a.txt is not on disk"));
    reader.click(cx, "proofread-list-more");
    let item = reader.frame(cx, |window| label(window, "proofread-narrow-no-editor"));
    assert_eq!(
        item.as_deref(),
        Some("Open in editor: this file is not on disk. Another branch may be checked out.")
    );
    reader.press(cx, "escape");
    reader.run(cx, "Finish review");
    reader.until(cx, "the panel alone", |window| {
        window.try_find("proofread-finish").is_some()
    });
    reader.press(cx, "secondary-shift-e");
    reader.until(cx, "the reason", |window| {
        in_view(window).is_some_and(|said| said.contains("a.txt is not on disk"))
    });

    // With nothing to read there is no line above the diff at all.
    let setup = Setup::new();
    setup.set_environment(cx);
    support::write_preferences(&setup.state(), r#""editor": "vscode""#);
    let entry = support::Entry::State(setup.sources(), Some(StateStore::at(setup.state())));
    let (handle, _) = support::open_app(cx, entry);
    let reader = Reader {
        root: setup.root,
        handle,
    };
    reader.frame(cx, |_| ());
    reader.press(cx, "secondary-shift-e");
    reader.until(cx, "the reason", |window| {
        in_view(window).as_deref() == Some("Choose a file first.")
    });
}

#[gpui_kit::test]
fn with_nothing_chosen_the_settings_open_at_the_editors_that_are_there(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, "");
    assert!(reader.frame(cx, |window| window.try_find(BUTTON).is_none()));
    reader.press(cx, "secondary-shift-e");
    let row = "proofread-setting/editor";
    reader.until(cx, "the settings", |window| {
        label(window, row).is_some_and(|label| label.contains("Choose an editor"))
    });
    reader.click(cx, row);
    let offered = reader.frame(cx, |window| {
        crate::support::plugins::labels_of(window, gpui_kit::Role::MenuItemCheckBox)
            .into_iter()
            .chain(crate::support::plugins::labels_of(
                window,
                gpui_kit::Role::MenuItem,
            ))
            .collect::<Vec<_>>()
    });
    assert_eq!(offered, ["Visual Studio Code", "Custom command"]);
    cx.update_window(reader.handle, |_, window, cx| {
        window.within("popup-menu").click(0usize, cx);
    })
    .expect("choose it");
    reader.until(cx, "the choice", |window| {
        label(window, row).is_some_and(|label| label.contains("Visual Studio Code"))
    });
    reader.press(cx, "escape");
    assert_eq!(reader.opens(cx).first().map(String::as_str), Some("--goto"));
    let saved = support::preferences_beside(&reader.root.path().join("state/workspace.json"));
    support::wait_for_file(cx, &saved);
    let saved = std::fs::read_to_string(saved).expect("the preferences");
    assert!(saved.contains(r#""editor": "vscode""#), "{saved}");
}

#[gpui_kit::test]
fn a_command_counts_once_it_has_a_place_for_the_file(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, r#""editor": "command""#);
    // Where the row is cut off, so that what is said under it has to be shown.
    let small = gpui_kit::size(gpui_kit::px(728.), gpui_kit::px(462.));
    cx.simulate_window_resize(reader.handle, small);
    // With no command yet the key leads to its row.
    reader.press(cx, "secondary-shift-e");
    let field = "proofread-setting/editor-command";
    let problem = "proofread-setting-problem/editor-command";
    reader.until(cx, "the row", |window| window.try_find(field).is_some());
    for (typed, why) in [
        ("code --wait", "{file}"),
        ("./code {file}", "full path"),
        ("sh -c 'code {file}'", "longer text"),
        ("code '{file}", "not closed"),
    ] {
        support::type_into(cx, reader.handle, field, "");
        reader.press(cx, "secondary-a");
        cx.update_window(reader.handle, |_, window, cx| window.input(typed, cx))
            .expect("type");
        reader.press(cx, "enter");
        reader.until(cx, why, |window| {
            let said = window.try_find(problem);
            said.is_some_and(|said| {
                let bottom = said.bounds().bottom();
                said.label().is_some_and(|label| label.contains(why))
                    && said.visible()
                    && bottom <= window.viewport_size().height
            })
        });
    }
    reader.press(cx, "secondary-a");
    cx.update_window(reader.handle, |_, window, cx| {
        window.input("code -x 'a b' +{line} {file}", cx)
    })
    .expect("type");
    reader.press(cx, "enter");
    reader.until(cx, "no problem", |window| {
        window.try_find(problem).is_none()
    });
    reader.press(cx, "escape");
    reader.until(cx, "the review", |window| window.try_find(field).is_none());
    let file = reader.file("a.txt").display().to_string();
    assert_eq!(reader.opens(cx), ["-x", "a b", "+20", &file]);
}

#[gpui_kit::test]
fn an_editor_that_is_gone_or_does_not_start_is_named(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let broken = setup.program("broken", "#!/not/there\n");
    let reader = setup.open(cx, r#""editor": "zed""#);
    let said = reader.refuses(cx);
    assert!(said.contains("Zed was not found"), "{said}");
    support::run_command_via(cx, reader.handle, "Settings: editor to open files in");
    reader.until(cx, "its row says so", |window| {
        label(window, "proofread-setting-problem/editor")
            .is_some_and(|label| label.contains("Zed was not found"))
    });
    reader.press(cx, "escape");
    support::write_preferences(
        &reader.root.path().join("state/workspace.json"),
        r#""editor": "command", "editor_command": "broken {file}""#,
    );
    support::refocus(cx, reader.handle);
    reader.press(cx, "secondary-shift-e");
    let name = broken.display().to_string();
    reader.until(cx, "the program's name", |window| {
        label(window, NOTE)
            .is_some_and(|label| label.contains(&name) && label.contains("could not be started"))
    });
}

#[gpui_kit::test]
fn a_hostile_name_is_one_argument(cx: &mut TestAppContext) {
    let mut names = [
        "-rf",
        "$(touch pwned)",
        "a\nb.txt",
        "it's \"x\".txt",
        "line:9",
        "{line}",
        "\\back",
        "~",
    ];
    names.sort_unstable();
    let setup = Setup::new().changing(&names);
    let reader = setup.open(
        cx,
        r#""editor": "command", "editor_command": "code +{line} {file} --at={file}:{line}""#,
    );
    let mut seen = Vec::new();
    for position in 1..=names.len() {
        reader.go_to(cx, position);
        let given = reader.opens(cx);
        assert_eq!(given.len(), 3, "{given:?}");
        assert!(given[0].starts_with('+'), "{given:?}");
        assert_eq!(given[2], format!("--at={}:{}", given[1], &given[0][1..]));
        seen.push(given[1].clone());
    }
    seen.sort_unstable();
    let mut files = names.map(|name| reader.file(name).display().to_string());
    files.sort_unstable();
    assert_eq!(seen, files);
    assert!(!reader.file("pwned").exists());
}

#[gpui_kit::test]
fn a_file_that_differs_on_disk_opens_where_the_line_is_now(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, r#""editor": "vscode""#);
    let path = reader.file("a.txt");
    let at = |line: usize| format!("{}:{line}", path.display());
    std::fs::write(&path, format!("above\nabove\n{}", text("new"))).expect("change it");
    assert_eq!(reader.opens(cx)[1], at(22));
    reader.until(cx, "what is said", |window| {
        label(window, NOTE).is_some_and(|label| {
            label.contains("a.txt on disk differs") && label.contains("line 22")
        })
    });
    std::fs::write(&path, format!("{}{}", text("new"), text("new"))).expect("twice");
    assert_eq!(reader.opens(cx)[1], at(20));
    reader.until(cx, "that the line is not sure", |window| {
        label(window, NOTE).is_some_and(|label| {
            label.contains("Opened it at line 20, which may be another line there.")
        })
    });
    std::fs::write(&path, text("new")).expect("as it was");
    assert_eq!(reader.opens(cx)[1], at(20));
    reader.until(cx, "nothing", |window| label(window, NOTE).is_none());
}

#[gpui_kit::test]
fn what_is_no_file_of_the_checkout_is_not_opened(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let outside = setup.root.path().join("secret");
    std::fs::write(&outside, "secret").expect("a file outside");
    let reader = setup.open(cx, r#""editor": "vscode""#);
    let path = reader.file("a.txt");

    std::fs::remove_file(&path).expect("delete it");
    assert!(reader.refuses(cx).contains("a.txt is not on disk"));
    assert!(reader.command(cx).contains("is not on disk"));
    reader.frame(cx, |window| {
        let button = window.find(BUTTON.to_owned());
        assert_eq!(button.disabled(), Some(true));
        let why = button.description().expect("the reason");
        assert!(why.contains("a.txt is not on disk"), "{why}");
    });

    for (target, why) in [
        (outside.as_path(), "leads out of the checkout"),
        (Path::new("../secret"), "leads out of the checkout"),
        (Path::new(".git/config"), "leads out of the checkout"),
        (Path::new("."), "leads out of the checkout"),
        (Path::new("nothing"), "is not on disk"),
    ] {
        symlink(target, &path).expect("a link");
        reader.press(cx, "secondary-shift-e");
        reader.until(cx, why, |window| {
            label(window, NOTE).is_some_and(|label| label.contains(why))
        });
        assert!(reader.command(cx).contains(why), "{target:?}");
        std::fs::remove_file(&path).expect("take it away");
    }
    std::fs::create_dir(&path).expect("a folder");
    reader.press(cx, "secondary-shift-e");
    reader.until(cx, "that it is no file", |window| {
        label(window, NOTE).is_some_and(|label| label.contains("not an ordinary file"))
    });
    assert!(!reader.root.path().join("said/arguments").exists());
}

#[gpui_kit::test]
fn the_sample_and_another_machine_have_no_files_here(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, r#""editor": "vscode""#);
    support::run_command_via(cx, reader.handle, "Open sample review");
    reader.until(cx, "the sample", |window| {
        label(window, "proofread-file-indicator").is_some_and(|at| !at.ends_with("of 1"))
    });
    let why = "no files on disk";
    reader.press(cx, "secondary-shift-e");
    reader.until(cx, why, |window| {
        label(window, NOTE).is_some_and(|label| label.contains(why))
    });
    assert!(reader.command(cx).contains(why));

    let setup = Setup::new().changing(&["a.txt"]);
    setup.set_environment(cx);
    support::write_preferences(&setup.state(), r#""editor": "vscode""#);
    let path = setup.file("");
    let connector: Arc<dyn Connector> = Arc::new(|_: &Alias| {
        let pipe = |error: std::io::Error| proofread_git::Problem::new(error.to_string());
        let (helper_input, output) = std::io::pipe().map_err(pipe)?;
        let (input, helper_output) = std::io::pipe().map_err(pipe)?;
        std::thread::spawn(move || {
            proofread_remote::serve_with_budget(
                helper_input,
                helper_output,
                proofread_remote::CONTENT_BUDGET,
            )
        });
        Ok(Channel::new(input, output))
    });
    let alias = Alias::new("build-box").expect("an alias");
    let location = RemoteLocation::new(alias, path).expect("a location");
    let location = RepositoryLocation::Remote(location);
    let store = StateStore::at(setup.state());
    let opening = cx.update(|cx| {
        proofread::open_with_location(setup.sources(), Some(store), location, connector, cx)
    });
    let (handle, _) = support::settle_opening(cx, opening);
    let reader = Reader {
        root: setup.root,
        handle,
    };
    reader.until(cx, "the remote commit", |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    let why = "The files are on build-box";
    assert!(reader.refuses(cx).contains(why));
    assert!(reader.command(cx).contains(why));
}

/// A checkout of some repository, and the pull request of `octo/proofread`.
fn beside_a_pull_request(cx: &mut TestAppContext, remote: Option<&str>) -> (Reader, GitHub) {
    let setup = Setup::new();
    let pull = pull_request();
    for changed in &pull.files {
        if let Some(new) = changed.new {
            let folder = setup.file(changed.path);
            std::fs::create_dir_all(folder.parent().expect("a folder")).expect("it");
            setup.write(changed.path, new);
        }
    }
    setup.write("other.txt", "other\n");
    setup.commit("Begin");
    if let Some(remote) = remote {
        setup.repository.remote("fork", remote).expect("a remote");
    }
    let github = GitHub::serving([pull]);
    cx.executor().allow_parking();
    cx.update(proofread::init);
    setup.set_environment(cx);
    support::write_preferences(&setup.state(), r#""editor": "vscode""#);
    let sources = setup
        .sources()
        .with_bundled_dir(bundled_plugins())
        .with_forge_api_base("github", github.url());
    let store = StateStore::at(setup.state());
    let entry = support::Entry::Repository(sources, Some(store), setup.file(""));
    let (handle, view) = support::open_app(cx, entry);
    cx.update(|cx| {
        let host = view.read(cx).extensions().clone();
        host.update(cx, |host, _| {
            host.keep_forge_account_unchecked("github", "ghp_exampleAccessToken0123456789")
        })
    })
    .expect("keep the account");
    let reader = Reader {
        root: setup.root,
        handle,
    };
    reader.until(cx, "the repository", |window| {
        window.try_find("proofread-file-indicator").is_some()
    });
    crate::support::plugins::open_pull_request(cx, handle);
    reader.until(cx, "the pull request", |window| {
        window.try_find("proofread-write-finding").is_some()
            && window.try_find("proofread-file-indicator").is_some()
    });
    (reader, github)
}

#[gpui_kit::test]
fn a_pull_request_opens_from_a_checkout_of_its_own_repository(cx: &mut TestAppContext) {
    let (reader, _github) = beside_a_pull_request(cx, Some("git@github.com:Octo/proofread.git"));
    let given = reader.opens(cx);
    let files = pull_request().files;
    let place = format!("{}:", reader.file(files[1].path).display());
    assert!(given[1].starts_with(&place), "{given:?}");
}

#[gpui_kit::test]
fn a_pull_request_of_another_repository_gives_the_reason(cx: &mut TestAppContext) {
    let (reader, _github) = beside_a_pull_request(cx, Some("https://github.com/octo/other.git"));
    let why = "is not octo/proofread";
    assert!(reader.refuses(cx).contains(why));
    assert!(reader.command(cx).contains(why));
}
