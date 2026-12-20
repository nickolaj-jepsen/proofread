use crate::support;

use std::path::{Path, PathBuf};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};
use tempfile::TempDir;

struct Folder {
    dir: TempDir,
}

impl Folder {
    fn new() -> Self {
        Self {
            dir: TempDir::new().expect("a temporary directory"),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn repository(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(&path, &options).expect("a new repository");
        std::fs::write(path.join("README.md"), format!("# {name}\n")).expect("write a file");
        let mut index = repository.index().expect("the index");
        index
            .add_path(Path::new("README.md"))
            .expect("stage the file");
        index.write().expect("write the index");
        let tree = repository
            .find_tree(index.write_tree().expect("write the tree"))
            .expect("the tree");
        let author = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_700_000_000, 0),
        )
        .expect("a signature");
        repository
            .commit(Some("HEAD"), &author, &author, "Begin", &tree, &[])
            .expect("commit");
        path
    }

    fn plain(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).expect("make a folder");
        path
    }
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

fn restart(
    cx: &mut TestAppContext,
    state: &TempDir,
    visited: &[&Path],
    active: Option<&Path>,
    start: Option<&Path>,
) -> AnyWindowHandle {
    use proofread_workspace_store::{
        SavedRepository, SavedWorkspace, SavedWorktree, WorkspaceStore,
    };
    let identity = |path: &Path| path.join(".git").display().to_string();
    let file = state.path().join("state/workspace.json");
    let recents = visited
        .iter()
        .map(|path| {
            let name = path.file_name().expect("a folder name").to_string_lossy();
            SavedRepository::new(identity(path), name, *path)
        })
        .collect();
    let active = active.map(|path| SavedWorktree::new(identity(path), path));
    WorkspaceStore::at(&file)
        .save(&SavedWorkspace::new(recents, active, None))
        .expect("write the workspace state");
    cx.update(proofread::init);
    let sources =
        proofread::ExtensionSources::at(state.path().join("plugins"), state.path().join("data"));
    let store = Some(proofread::StateStore::at(file));
    let entry = match start {
        Some(start) => support::Entry::Repository(sources, store, start.to_path_buf()),
        None => support::Entry::State(sources, store),
    };
    let (handle, _view) = support::open_app(cx, entry);
    handle
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    mut done: impl FnMut(&mut gpui_kit::Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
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
        assert!(
            std::time::Instant::now() < deadline,
            "the window never reached the expected state"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn titlebar_repository(window: &gpui_kit::Window) -> Option<String> {
    window
        .try_find("proofread-titlebar-repository")
        .and_then(|name| name.label().map(str::to_owned))
}

fn titlebar_context(window: &gpui_kit::Window) -> Option<String> {
    window
        .try_find("proofread-context")
        .and_then(|context| context.label().map(str::to_owned))
}

fn show_sample(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    support::run_command_via(cx, handle, "Open sample review");
    settle_until(cx, handle, |window| {
        titlebar_context(window).as_deref() == Some("Sample review")
    });
}

fn answer_folder_dialog(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    keys: &str,
    chosen: Option<&Path>,
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press(keys, cx);
    })
    .expect("press the keys");
    cx.run_until_parked();
    assert!(
        cx.did_prompt_for_paths(),
        "{keys} asks the system for a folder"
    );
    cx.simulate_path_prompt_response(|options| {
        assert!(
            options.directories && !options.files && !options.multiple,
            "one folder is asked for, never a file"
        );
        chosen.map(|path| vec![path.to_path_buf()])
    });
}

#[gpui_kit::test]
fn ctrl_o_asks_the_system_for_a_folder_and_opens_the_repository_in_it(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let handle = open_proofread(cx);
    answer_folder_dialog(cx, handle, "secondary-o", Some(&alpha));
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("alpha")
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-o", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find(format!("proofread-repository/{}", alpha.display()))
                .is_some(),
            "the repository chosen in the dialog is listed as visited"
        );
    })
    .expect("open the repository picker");
}

#[gpui_kit::test]
fn cancelling_the_folder_dialog_changes_nothing(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    show_sample(cx, handle);
    answer_folder_dialog(cx, handle, "secondary-o", None);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(titlebar_context(window).as_deref(), Some("Sample review"));
        assert!(
            window.try_find("proofread-picker").is_none(),
            "nothing opens in the dialog's place"
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_chosen_folder_that_is_not_a_repository_keeps_the_window_and_says_why(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let notes = folder.plain("notes");
    let handle = open_proofread(cx);
    show_sample(cx, handle);
    answer_folder_dialog(cx, handle, "secondary-o", Some(&notes));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-repository-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let problem = window.find("proofread-repository-problem");
        assert_eq!(problem.role(), Some(Role::Alert));
        let label = problem.label().unwrap_or_default();
        assert!(
            label.contains("does not look like a Git repository")
                && label.matches(&notes.display().to_string()).count() == 1,
            "the picker names the folder once and says what it is not: {label}"
        );
        assert_eq!(titlebar_context(window).as_deref(), Some("Sample review"));
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn the_repository_picker_lists_visited_repositories_then_the_folder_dialog(
    cx: &mut TestAppContext,
) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let handle = open_proofread(cx);
    answer_folder_dialog(cx, handle, "secondary-o", Some(&alpha));
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("alpha")
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        assert_eq!(
            support::picker_input(window)
                .and_then(|field| field.label().map(str::to_owned))
                .as_deref(),
            Some("Switch review or repository"),
            "the picker is named for what it does"
        );
        let rows: Vec<String> = window
            .within("proofread-picker")
            .find_all_by_role(Role::Button)
            .iter()
            .filter_map(|row| row.label().map(str::to_owned))
            .filter(|label| label == "alpha" || label == "Browse for a folder…")
            .collect();
        assert_eq!(rows, ["alpha", "Browse for a folder…"]);
        window.click("proofread-repository-browse", cx);
    })
    .expect("choose Browse for a folder");
    cx.run_until_parked();
    assert!(
        cx.did_prompt_for_paths(),
        "Browse for a folder asks the system for one"
    );
    cx.simulate_path_prompt_response(|_| None);
}

#[gpui_kit::test]
fn the_palette_names_both_ways_to_a_repository_with_their_keys(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            support::command_label(window, cx, "open repository", "open-repository").as_deref(),
            Some(format!("Open repository… · {}", proofread_keys::written("Ctrl+O")).as_str())
        );
        assert_eq!(
            support::command_label(window, cx, "switch repository", "switch-repository").as_deref(),
            Some(
                format!(
                    "Switch repository… · {}",
                    proofread_keys::written("Ctrl+Shift+O")
                )
                .as_str()
            )
        );
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_folder_inside_a_repository_offers_it_and_enter_opens_it(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let src = alpha.join("src");
    std::fs::create_dir_all(&src).expect("make a folder in the checkout");
    let handle = open_proofread(cx);
    show_sample(cx, handle);
    answer_folder_dialog(cx, handle, "secondary-o", Some(&src));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-repository-problem").is_some()
    });
    let offered = format!("proofread-repository-nearby/{}", alpha.display());
    cx.update_window(handle, |_, window, cx| {
        let problem = window.find("proofread-repository-problem");
        assert_eq!(
            problem.label(),
            Some("src is not a repository; it is inside alpha.")
        );
        assert_eq!(
            window.find(offered.clone()).label(),
            Some(format!("Open alpha · {}", alpha.display()).as_str()),
            "the repository is offered with where it is"
        );
        support::assert_highlighted(window, &offered);
        assert_eq!(titlebar_context(window).as_deref(), Some("Sample review"));
        window.press("enter", cx);
    })
    .expect("accept the repository offered");
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("alpha")
    });
}

#[gpui_kit::test]
fn a_typed_folder_of_repositories_lists_them_under_the_path(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let beta = folder.repository("beta");
    folder.plain("notes");
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(folder.path().to_string_lossy().as_ref(), cx);
        window.press("enter", cx);
    })
    .expect("type the folder's path");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-repository-problem").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let expected = format!(
            "{} is not a repository; it holds 2 repositories.",
            folder
                .path()
                .file_name()
                .expect("a folder name")
                .to_string_lossy()
        );
        assert_eq!(
            window.find("proofread-repository-problem").label(),
            Some(expected.as_str())
        );
        for repository in [&alpha, &beta] {
            let row = format!("proofread-repository-nearby/{}", repository.display());
            assert!(
                window.try_find(row).is_some(),
                "{} is offered",
                repository.display()
            );
        }
        assert_eq!(
            support::picker_input(window).and_then(|field| field.value().map(str::to_owned)),
            Some(folder.path().display().to_string())
        );
        window.click(
            format!("proofread-repository-nearby/{}", beta.display()),
            cx,
        );
    })
    .expect("choose the second repository");
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("beta")
    });
}

#[gpui_kit::test]
fn with_nothing_open_the_window_lists_the_repositories_visited(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let names = ["one", "two", "three", "four", "five", "six"];
    let visited: Vec<PathBuf> = names.iter().map(|name| folder.repository(name)).collect();
    let state = TempDir::new().expect("a temporary state directory");
    let paths: Vec<&Path> = visited.iter().map(PathBuf::as_path).collect();
    let handle = restart(cx, &state, &paths, None, None);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let listed: Vec<String> = window
            .within("proofread-empty-visited")
            .find_all_by_role(Role::Button)
            .iter()
            .filter_map(|row| row.label().map(str::to_owned))
            .collect();
        let expected: Vec<String> = visited
            .iter()
            .zip(names)
            .take(5)
            .map(|(path, name)| format!("Open {name} · {}", path.display()))
            .collect();
        assert_eq!(listed, expected);
        assert_eq!(titlebar_context(window).as_deref(), Some("No repository"));
        assert!(window.try_find("proofread-review-switch").is_some());
        window.click(
            format!("proofread-empty-visited/{}", visited[1].display()),
            cx,
        );
    })
    .expect("choose a visited repository");
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("two")
    });
}

#[gpui_kit::test]
fn a_repository_named_on_the_command_line_opens_in_place_of_the_last_one(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let beta = folder.repository("beta");
    let state = TempDir::new().expect("a temporary state directory");
    let handle = restart(cx, &state, &[&alpha], Some(&alpha), Some(&beta));
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("beta")
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-shift-o", cx);
        window.render_frame(cx);
        for repository in [&alpha, &beta] {
            let row = format!("proofread-repository/{}", repository.display());
            assert!(
                window.try_find(row).is_some(),
                "{} is listed",
                repository.display()
            );
        }
    })
    .expect("open the repository picker");
}

#[gpui_kit::test]
fn a_folder_named_on_the_command_line_that_is_not_a_repository_says_why(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let notes = folder.plain("notes");
    let state = TempDir::new().expect("a temporary state directory");
    let handle = restart(cx, &state, &[&alpha], Some(&alpha), Some(&notes));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-repository-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let label = window
            .find("proofread-repository-problem")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            label.contains(&notes.display().to_string()),
            "the picker names the folder: {label}"
        );
        assert_eq!(titlebar_context(window).as_deref(), Some("No repository"));
        assert!(titlebar_repository(window).is_none());
    })
    .expect("render the Proofread window");
}

#[gpui_kit::test]
fn a_later_command_opens_its_repository_in_the_same_window(cx: &mut TestAppContext) {
    let folder = Folder::new();
    let alpha = folder.repository("alpha");
    let beta = folder.repository("beta");
    let notes = folder.plain("notes");
    let local = |path: &Path| Some(proofread::RepositoryLocation::Local(path.to_path_buf()));
    cx.update(proofread::init);
    let (handle, view) = support::open_app(cx, support::Entry::Default);
    let (sender, arrivals) = proofread::arrivals();
    // One that came before the window did.
    assert!(sender.send(local(&alpha)));
    cx.update(|cx| proofread::follow_arrivals(handle, &view, arrivals, cx));
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("alpha")
    });
    assert!(sender.send(local(&beta)));
    settle_until(cx, handle, |window| {
        titlebar_repository(window).as_deref() == Some("beta")
    });

    show_sample(cx, handle);
    assert!(sender.send(None));
    assert!(sender.send(local(&beta)));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            titlebar_context(window).as_deref(),
            Some("Sample review"),
            "the repository already open keeps what is read"
        );
    })
    .expect("render the Proofread window");

    assert!(sender.send(local(&notes)));
    settle_until(cx, handle, |window| {
        window.try_find("proofread-repository-problem").is_some()
    });
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
}
