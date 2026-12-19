//! Opening the file being read in an editor, which here is a stand-in that
//! notes what it was given. The `PATH` holds nothing else, so no editor of the
//! person who runs the tests is started.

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
        self.press(cx, "ctrl-shift-e");
        self.started(cx)
    }

    /// Presses the key, and reads why nothing was opened.
    fn refuses(&self, cx: &mut TestAppContext) -> String {
        self.press(cx, "ctrl-shift-e");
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
            if at.is_some_and(|at| at.starts_with(&format!("File {position} "))) {
                return;
            }
            self.run(cx, "Next file");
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

    reader.until(cx, "the button", |window| window.try_find(BUTTON).is_some());
    reader.click(cx, BUTTON);
    reader.started(cx);
    support::run_command_via(cx, reader.handle, "Open the file in your editor");
    reader.started(cx);
}

#[gpui_kit::test]
fn with_nothing_chosen_the_settings_open_at_the_editors_that_are_there(cx: &mut TestAppContext) {
    let setup = Setup::new().changing(&["a.txt"]);
    let reader = setup.open(cx, "");
    assert!(reader.frame(cx, |window| window.try_find(BUTTON).is_none()));
    reader.press(cx, "ctrl-shift-e");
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
    // With no command yet the key leads to its row.
    reader.press(cx, "ctrl-shift-e");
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
        reader.press(cx, "ctrl-a");
        cx.update_window(reader.handle, |_, window, cx| window.input(typed, cx))
            .expect("type");
        reader.press(cx, "enter");
        reader.until(cx, why, |window| {
            label(window, problem).is_some_and(|label| label.contains(why))
        });
    }
    reader.press(cx, "ctrl-a");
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
    reader.press(cx, "ctrl-shift-e");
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
        label(window, NOTE).is_some_and(|label| label.contains("Line 20 was not found"))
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
    assert!(reader.frame(cx, |window| window.try_find(BUTTON).is_none()));

    for (target, why) in [
        (outside.as_path(), "leads out of the checkout"),
        (Path::new("../secret"), "leads out of the checkout"),
        (Path::new(".git/config"), "leads out of the checkout"),
        (Path::new("."), "leads out of the checkout"),
        (Path::new("nothing"), "is not on disk"),
    ] {
        symlink(target, &path).expect("a link");
        reader.press(cx, "ctrl-shift-e");
        reader.until(cx, why, |window| {
            label(window, NOTE).is_some_and(|label| label.contains(why))
        });
        assert!(reader.command(cx).contains(why), "{target:?}");
        std::fs::remove_file(&path).expect("take it away");
    }
    std::fs::create_dir(&path).expect("a folder");
    reader.press(cx, "ctrl-shift-e");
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
    reader.press(cx, "ctrl-shift-e");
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
        window.try_find("proofread-finding-menu").is_some()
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
