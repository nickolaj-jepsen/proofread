//! The settings page of what is kept on this device.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, Window};
use proofread_git::{BranchRequest, read_branch_comparison, read_copies, snapshot_uncommitted};

use crate::support;

const COPIES: &str = "proofread-setting-field/uncommitted-copies";
const CLEAR: &str = "proofread-copies-clear";
const CONFIRM: &str = "proofread-files-question-confirm";
const CANCEL: &str = "proofread-files-question-cancel";
const PROBLEM: &str = "proofread-setting-problem/uncommitted-copies";
const GONE: &str = "dev.example.gone";
const SECRET: &str = "made-up-key-0123456789";

struct Computer {
    root: tempfile::TempDir,
}

struct Session {
    handle: AnyWindowHandle,
}

impl Computer {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir(root.path().join("bin")).expect("a folder of programs");
        Self { root }
    }

    fn repository(&self, name: &str) -> PathBuf {
        let path = self.root.path().join(name);
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(&path, &options).expect("a repository");
        std::fs::write(path.join("notes.txt"), "alpha\n").expect("a file");
        let mut index = repository.index().expect("an index");
        index.add_path(Path::new("notes.txt")).expect("stage");
        index.write().expect("write the index");
        let tree = index.write_tree().expect("a tree");
        let tree = repository.find_tree(tree).expect("the tree");
        let ada = git2::Signature::new("Ada", "ada@example.com", &git2::Time::new(1, 0));
        let ada = ada.expect("a signature");
        repository
            .commit(Some("HEAD"), &ada, &ada, "Begin", &tree, &[])
            .expect("a commit");
        path.canonicalize().expect("the repository")
    }

    fn program(&self, name: &str) {
        let file = self.root.path().join("bin").join(name);
        let text = "#!/bin/sh\nprintf '%s\\n' \"${0##*/}\" \"$@\" > \"$HOME/new\"\n\
                    mv \"$HOME/new\" \"$HOME/said\"\n";
        std::fs::write(&file, text).expect("a program");
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).expect("executable");
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state/workspace.json")
    }

    fn secret(&self) -> PathBuf {
        let secrets = self.root.path().join("data/plugin-secrets");
        secrets.join(GONE).join("api_key")
    }

    fn keep_a_secret(&self) {
        let file = self.secret();
        std::fs::create_dir_all(file.parent().expect("its folder")).expect("its folder");
        std::fs::write(file, SECRET).expect("a secret");
    }

    fn start(&self, cx: &mut TestAppContext) -> Session {
        let root = self.root.path();
        cx.executor().allow_parking();
        cx.update(proofread::init);
        let path = std::env::var_os("PATH").expect("a PATH");
        let shell = std::env::split_paths(&path).find(|path| path.join("mv").is_file());
        let path = [root.join("bin")].into_iter().chain(shell);
        let environment: BTreeMap<OsString, OsString> = [
            (
                "PATH".into(),
                std::env::join_paths(path.take(2)).expect("a PATH"),
            ),
            ("HOME".into(), root.into()),
        ]
        .into();
        cx.update(|cx| proofread::set_environment(environment, cx));
        let sources = proofread::ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(root.join("bundled"));
        let store = proofread::StateStore::at(self.state());
        let entry = support::Entry::State(sources, Some(store));
        let (handle, _) = support::open_app(cx, entry);
        Session { handle }
    }
}

fn label(window: &Window, id: &str) -> Option<String> {
    let found = window.try_find(id.to_owned())?;
    found.label().map(str::to_owned)
}

fn about(window: &Window, id: &str) -> String {
    let found = window.try_find(id.to_owned());
    let about = found.and_then(|it| it.description().map(str::to_owned));
    about.unwrap_or_default()
}

fn shows(window: &Window, text: &str) -> bool {
    let found = support::find_all_by_name(window, text);
    found.iter().any(|element| element.visible())
}

fn says_anywhere(window: &Window, text: &str) -> bool {
    window.elements().iter().any(|element| {
        [element.label(), element.value(), element.description()]
            .into_iter()
            .flatten()
            .any(|said| said.contains(text))
    })
}

impl Session {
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

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id.to_owned(), cx);
        })
        .expect("click");
        self.frame(cx, |_| ());
    }

    fn run(&self, cx: &mut TestAppContext, command: &str) {
        support::run_command_via(cx, self.handle, command);
        self.frame(cx, |_| ());
    }

    fn close_settings(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            support::close_settings(window, cx);
        })
        .expect("close the settings");
    }

    fn review(&self, cx: &mut TestAppContext, repository: &Path, text: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            support::run_command(window, cx, "switch repository");
            window.render_frame(cx);
            support::click_picker_input(window, cx);
            window.input(repository.to_string_lossy().as_ref(), cx);
            window.click("proofread-repository-open", cx);
        })
        .expect("open the repository");
        std::fs::write(repository.join("notes.txt"), format!("alpha\n{text}\n")).expect("an edit");
        let is_there = |window: &Window| {
            let rows = window.elements().into_iter();
            let mut names = rows.filter_map(|row| support::name(&row).map(str::to_owned));
            names.any(|name| name.starts_with("Uncommitted changes"))
        };
        self.until(cx, "the uncommitted changes", is_there);
        self.run(cx, "Review uncommitted changes");
        self.until(cx, "the review", |window| shows(window, text));
    }

    fn write_a_finding(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            support::finding_menu(window, cx, 0);
        })
        .expect("choose the line");
        self.frame(cx, |_| ());
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.input("Why this line?", cx);
            window.press("ctrl-enter", cx);
        })
        .expect("write a finding");
        self.until(cx, "the finding", |window| shows(window, "Findings · 1"));
    }

    /// The page, once it has told how much there is.
    fn page(&self, cx: &mut TestAppContext) -> String {
        self.run(cx, "Settings: files on this device");
        self.until(cx, "the page", |window| {
            let about = about(window, COPIES);
            !about.is_empty() && !about.starts_with("Reading")
        });
        self.frame(cx, |window| about(window, COPIES))
    }
}

fn copy(repository: &Path, text: &str) -> BranchRequest {
    let file = repository.join("notes.txt");
    let before = std::fs::read(&file).expect("the file");
    std::fs::write(&file, format!("alpha\n{text}\n")).expect("an edit");
    let copy = snapshot_uncommitted(repository).expect("a copy");
    std::fs::write(file, before).expect("the file as it was");
    copy
}

fn opens(repository: &Path, copy: &BranchRequest) -> bool {
    let objects = repository.join(".git/proofread/snapshots/objects");
    let (folder, name) = copy.head().id().split_at(2);
    objects.join(folder).join(name).is_file()
}

/// What this process made and read last is in use, so something else is made
/// and read.
fn let_go(repository: &Path) -> BranchRequest {
    let last = copy(repository, "made last");
    let plain = BranchRequest::new(last.base().clone(), last.base().clone(), last.mode());
    read_branch_comparison(repository, &plain).expect("a commit");
    last
}

fn ids(repository: &Path) -> HashSet<String> {
    let objects = repository.join(".git/proofread/snapshots/objects");
    let folders = std::fs::read_dir(objects).expect("the copies").flatten();
    folders
        .filter(|folder| folder.file_name().len() == 2)
        .flat_map(|folder| {
            let start = folder.file_name().to_string_lossy().into_owned();
            let files = std::fs::read_dir(folder.path())
                .expect("a folder")
                .flatten();
            files
                .map(|file| format!("{start}{}", file.file_name().to_string_lossy()))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[gpui_kit::test]
fn old_copies_are_cleared_and_those_that_a_review_needs_stay(cx: &mut TestAppContext) {
    let computer = Computer::new();
    let [written, left, open] = ["written", "left", "open"].map(|name| computer.repository(name));
    let session = computer.start(cx);
    session.review(cx, &written, "with a finding");
    session.write_a_finding(cx);
    let written_copy = copy(&written, "with a finding");
    session.review(cx, &left, "and left");
    let left_copy = copy(&left, "and left");
    session.review(cx, &open, "and open");
    let open_copy = copy(&open, "and open");
    let others = [&written, &left, &open].map(|repository| copy(repository, "one more"));
    for repository in [&written, &left, &open] {
        let_go(repository);
    }
    let drafts = computer.root.path().join("state/drafts");
    let drafts = || -> BTreeMap<PathBuf, Vec<u8>> {
        let files = std::fs::read_dir(&drafts).expect("the drafts").flatten();
        files
            .map(|file| (file.path(), std::fs::read(file.path()).expect("a draft")))
            .collect()
    };
    let before = drafts();

    let said = session.page(cx);
    assert!(
        said.starts_with("9 copies, ") && said.contains(" in 3 repositories. "),
        "{said}"
    );
    session.click(cx, CLEAR);
    let question = session.frame(cx, |window| label(window, COPIES).expect("the question"));
    assert!(
        question.starts_with("Clear 4 old copies, ") && question.ends_with('?'),
        "{question}"
    );
    assert!(
        session
            .frame(cx, |window| about(window, COPIES))
            .contains("can no longer be reopened")
    );
    let focused = |window: &Window| window.find(CANCEL.to_owned()).focused();
    assert_eq!(session.frame(cx, focused), Some(true), "the way out first");
    session.click(cx, CANCEL);
    assert!(opens(&left, &left_copy));

    session.click(cx, CLEAR);
    session.click(cx, CONFIRM);
    session.until(cx, "the end", |window| {
        about(window, COPIES).starts_with("Deleted 4 copies, ")
    });
    let said = session.frame(cx, |window| about(window, COPIES));
    assert!(said.contains("5 copies, "), "{said}");
    assert!(opens(&written, &written_copy) && opens(&open, &open_copy));
    read_branch_comparison(&written, &written_copy).expect("all of it");
    read_branch_comparison(&open, &open_copy).expect("all of it");
    assert!(!opens(&left, &left_copy));
    for (repository, other) in [&written, &left, &open].into_iter().zip(&others) {
        assert!(!opens(repository, other));
    }
    assert_eq!(drafts(), before);
    assert_eq!(session.frame(cx, |window| label(window, PROBLEM)), None);

    session.close_settings(cx);
    session.until(cx, "the open review", |window| shows(window, "and open"));
}

#[gpui_kit::test]
fn a_copy_opened_after_the_question_stays(cx: &mut TestAppContext) {
    let computer = Computer::new();
    let repository = computer.repository("work");
    let session = computer.start(cx);
    session.review(cx, &repository, "and open");
    let first = copy(&repository, "first");
    let second = copy(&repository, "second");
    let_go(&repository);
    session.page(cx);
    session.click(cx, CLEAR);
    // As another running Proofread does.
    let used = proofread_git::use_copy(&repository, first.head().id()).expect("a copy");
    let third = copy(&repository, "third");
    let_go(&repository);
    session.click(cx, CONFIRM);
    session.until(cx, "the end", |window| {
        about(window, COPIES).starts_with("Deleted ")
    });
    let said = session.frame(cx, |window| about(window, COPIES));
    assert!(said.starts_with("Deleted 1 copy, "), "{said}");
    assert!(opens(&repository, &first), "it is in use");
    assert!(!opens(&repository, &second));
    assert!(opens(&repository, &third), "nobody was asked about it");
    drop(used);
}

#[gpui_kit::test]
fn what_could_not_be_deleted_is_said_and_can_be_tried_again(cx: &mut TestAppContext) {
    let computer = Computer::new();
    let repository = computer.repository("work");
    let session = computer.start(cx);
    session.review(cx, &repository, "and open");
    let first = copy(&repository, "first");
    let_go(&repository);
    session.page(cx);
    let folder = repository.join(".git/proofread/snapshots/objects");
    let folder = folder.join(&first.head().id()[..2]);
    let protect = |mode| {
        std::fs::set_permissions(&folder, PermissionsExt::from_mode(mode)).expect("set the mode");
    };
    let before = ids(&repository);
    protect(0o555);
    session.click(cx, CLEAR);
    session.click(cx, CONFIRM);
    session.until(cx, "the problem", |window| label(window, PROBLEM).is_some());
    protect(0o755);
    let problem = session.frame(cx, |window| label(window, PROBLEM).expect("it"));
    assert!(
        problem.contains("1 file in ") && problem.contains("could not be deleted"),
        "{problem}"
    );
    assert_eq!(ids(&repository), before, "the copy is whole");

    session.click(cx, CLEAR);
    session.click(cx, CONFIRM);
    session.until(cx, "the end", |window| {
        about(window, COPIES).starts_with("Deleted 1 copy, ")
    });
    assert_eq!(session.frame(cx, |window| label(window, PROBLEM)), None);
    assert!(!opens(&repository, &first));
    let left = read_copies(&repository, &HashSet::new()).expect("the copies");
    assert!(left.expect("some").old.is_empty());
}

#[gpui_kit::test]
fn the_files_are_named_and_opened(cx: &mut TestAppContext) {
    const PREFERENCES: &str = "proofread-files-open/preferences-file";
    const REVIEWS: &str = "proofread-files-open/review-files";
    let computer = Computer::new();
    let session = computer.start(cx);
    let said = computer.root.path().join("said");
    let opened = |session: &Session, cx: &mut TestAppContext| {
        session.until(cx, "the program", |_| said.exists());
        let text = std::fs::read_to_string(&said).expect("its arguments");
        std::fs::remove_file(&said).expect("ready for the next");
        text
    };
    let none = session.page(cx);
    assert_eq!(
        none,
        "None. One is made for each review of uncommitted changes."
    );
    let disabled = |id: &'static str| move |window: &Window| window.find(id.to_owned()).disabled();
    assert_eq!(
        session.frame(cx, disabled(PREFERENCES)),
        Some(true),
        "nothing is saved"
    );
    assert_eq!(session.frame(cx, disabled(REVIEWS)), Some(true));
    let state = computer.state();
    let state_dir = state.parent().expect("its folder");
    let state = state_dir.display().to_string();
    // When TMPDIR lives inside HOME (as on GitHub Actions runners), the UI
    // shortens the displayed path with `~`, while xdg-open still receives the
    // full path.
    let shown_state = std::env::home_dir()
        .filter(|home| home.parent().is_some())
        .and_then(|home| state_dir.strip_prefix(home).ok().map(Path::to_path_buf))
        .map_or_else(
            || state.clone(),
            |rest| Path::new("~").join(rest).display().to_string(),
        );
    assert_eq!(
        session.frame(cx, |window| about(
            window,
            "proofread-setting-field/review-files"
        )),
        format!("Nothing yet.\n{shown_state}")
    );
    let version = format!("Proofread {}", env!("CARGO_PKG_VERSION"));
    session.frame(cx, |window| {
        assert_eq!(
            label(window, "proofread-setting-field/version"),
            Some(version)
        );
    });
    session.close_settings(cx);

    support::write_preferences(&computer.state(), r#""wrap_lines": false"#);
    session.page(cx);
    let file = support::preferences_beside(&computer.state());
    let problem = "proofread-setting-problem/preferences-file";
    session.click(cx, PREFERENCES);
    session.until(cx, "the problem", |window| label(window, problem).is_some());
    let why = session.frame(cx, |window| label(window, problem).expect("it"));
    assert!(
        why.contains("was not found on your PATH.") && why.contains("Reviewing: Open files in"),
        "{why}"
    );

    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    computer.program(opener);
    session.click(cx, PREFERENCES);
    let given = opened(&session, cx);
    assert_eq!(given, format!("{opener}\n{}\n", file.display()));
    assert_eq!(session.frame(cx, |window| label(window, problem)), None);
    session.click(cx, REVIEWS);
    assert_eq!(opened(&session, cx), format!("{opener}\n{state}\n"));
    session.close_settings(cx);

    // The chosen editor opens a file, and a folder stays the desktop's.
    computer.program("code");
    support::write_preferences(&computer.state(), r#""editor": "vscode""#);
    let mut again = cx.new_app();
    let session = computer.start(&mut again);
    session.page(&mut again);
    session.click(&mut again, PREFERENCES);
    let given = opened(&session, &mut again);
    assert!(given.starts_with("code\n"), "{given}");
    assert!(given.contains(&file.display().to_string()), "{given}");
    session.click(&mut again, REVIEWS);
    assert!(opened(&session, &mut again).starts_with(opener));
    session.close_settings(&mut again);

    // The file says which editor, so one that does not start cannot be what
    // keeps it from being opened.
    for (choice, command) in [("vscodium", "null"), ("command", r#""no-such {file}""#)] {
        let both = format!(r#""editor": "{choice}", "editor_command": {command}"#);
        support::write_preferences(&computer.state(), &both);
        let mut again = cx.new_app();
        let session = computer.start(&mut again);
        session.page(&mut again);
        session.click(&mut again, PREFERENCES);
        let given = opened(&session, &mut again);
        assert_eq!(given, format!("{opener}\n{}\n", file.display()));
        assert_eq!(
            session.frame(&mut again, |window| label(window, problem)),
            None
        );
    }
}

#[gpui_kit::test]
fn what_is_left_of_deleted_copies_is_not_called_a_copy(cx: &mut TestAppContext) {
    let computer = Computer::new();
    let repository = computer.repository("work");
    let session = computer.start(cx);
    session.review(cx, &repository, "and open");
    // A stopped delete takes the copy first and leaves its files.
    let store = repository.join(".git/proofread/snapshots/objects");
    for id in ids(&repository) {
        let (folder, name) = id.split_at(2);
        let file = store.join(folder).join(name);
        let store = git2::Repository::open_bare(repository.join(".git/proofread/snapshots"));
        let id = git2::Oid::from_str(&id).expect("an id");
        if store.expect("the store").find_commit(id).is_ok() {
            std::fs::remove_file(file).expect("delete the copy");
        }
    }
    let said = session.page(cx);
    assert!(
        said.starts_with("What is left of deleted copies, "),
        "{said}"
    );
    session.click(cx, CLEAR);
    session.frame(cx, |window| {
        let question = label(window, COPIES).expect("the question");
        assert!(
            question.starts_with("Clear what is left of deleted copies, "),
            "{question}"
        );
        assert_eq!(about(window, COPIES), "No review can be read from it.");
    });
    session.click(cx, CONFIRM);
    session.until(cx, "the end", |window| {
        about(window, COPIES).starts_with("Deleted what was left, ")
    });
    let said = session.frame(cx, |window| about(window, COPIES));
    assert!(said.ends_with(" None. One is made for each review of uncommitted changes."));
}

#[gpui_kit::test]
fn the_copy_of_a_review_stays_while_its_worktree_is_away(cx: &mut TestAppContext) {
    let computer = Computer::new();
    let repository = computer.repository("work");
    let worktree = computer.root.path().join("linked");
    let of = git2::Repository::open(&repository).expect("the repository");
    of.worktree("linked", &worktree, None).expect("a worktree");
    let session = computer.start(cx);
    session.review(cx, &worktree, "in the worktree");
    session.write_a_finding(cx);
    let written = copy(&worktree, "in the worktree");
    session.review(cx, &repository, "and open");
    let other = copy(&repository, "no review of it");
    let_go(&repository);
    // As a disk that is not mounted.
    std::fs::rename(&worktree, computer.root.path().join("away")).expect("move it");
    session.page(cx);
    session.click(cx, CLEAR);
    session.click(cx, CONFIRM);
    session.until(cx, "the end", |window| {
        about(window, COPIES).starts_with("Deleted ")
    });
    assert!(opens(&repository, &written));
    assert!(!opens(&repository, &other));
}

#[gpui_kit::test]
fn nothing_is_gone_while_managed_json_cannot_be_read(cx: &mut TestAppContext) {
    let field = format!("proofread-setting-field/plugin-secrets-orphaned/{GONE}");
    let computer = Computer::new();
    computer.keep_a_secret();
    let managed = support::preferences_beside(&computer.state()).with_file_name("managed.json");
    std::fs::create_dir_all(managed.parent().expect("its folder")).expect("its folder");
    std::fs::write(&managed, "{").expect("a broken managed.json");
    let session = computer.start(cx);
    session.page(cx);
    assert_eq!(session.frame(cx, |window| label(window, &field)), None);
    session.close_settings(cx);

    std::fs::write(&managed, r#"{"version": 1}"#).expect("a managed.json");
    let mut again = cx.new_app();
    let session = computer.start(&mut again);
    session.page(&mut again);
    session.until(&mut again, "the secrets", |window| {
        label(window, &field).is_some()
    });
}

#[gpui_kit::test]
fn the_secrets_of_a_plugin_that_is_gone_can_be_deleted(cx: &mut TestAppContext) {
    let field = format!("proofread-setting-field/plugin-secrets-orphaned/{GONE}");
    let delete = format!("proofread-orphan-delete/{GONE}");
    let computer = Computer::new();
    computer.keep_a_secret();
    let broken = computer.root.path().join("plugins/broken");
    std::fs::create_dir_all(&broken).expect("a plugin");
    std::fs::write(broken.join("gpui-shell.json"), "{").expect("its manifest");
    let session = computer.start(cx);
    session.page(cx);
    assert_eq!(
        session.frame(cx, |window| label(window, &field)),
        None,
        "it can be the one that cannot be read"
    );
    session.close_settings(cx);

    std::fs::remove_dir_all(broken).expect("deleted by hand");
    session.page(cx);
    session.until(cx, "the secrets", |window| label(window, &field).is_some());
    session.frame(cx, |window| {
        assert_eq!(
            about(window, &field),
            "Its folder is gone. Still kept: api_key."
        );
        assert!(!says_anywhere(window, SECRET));
    });
    session.click(cx, &delete);
    session.frame(cx, |window| {
        let question = format!("Delete the secrets of {GONE}?");
        assert_eq!(label(window, &field), Some(question));
        assert_eq!(
            about(window, &field),
            "api_key is deleted from this device."
        );
    });
    session.click(cx, CANCEL);
    assert!(computer.secret().exists());
    session.click(cx, &delete);
    session.click(cx, CONFIRM);
    session.until(cx, "it to go", |window| label(window, &field).is_none());
    assert!(!computer.secret().exists());
}
