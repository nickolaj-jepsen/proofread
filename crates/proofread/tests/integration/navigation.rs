//! UI integration tests: navigate repositories, existing worktrees, and refs.
//!
//! Every test drives the production Proofread window: the chrome's breadcrumb,
//! its searchable pickers, the history rows, and the detail region, through the
//! same pointer and keyboard surfaces a reviewer has. Repositories are
//! temporary, created per test with libgit2 (including their linked worktrees),
//! and the durable state of every checkout is compared before and after the
//! workflow: inspecting a ref or opening another worktree changes nothing.

use crate::support;
use proofread_ui_repositories::identity as history_identity;

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};
use tempfile::TempDir;

/// A temporary real repository, created with libgit2.
struct Fixture {
    dir: TempDir,
    repository: git2::Repository,
}

impl Fixture {
    fn empty() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        Self { dir, repository }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The directory name the chrome shows for this repository.
    fn display_name(&self) -> String {
        self.path()
            .file_name()
            .expect("a directory name")
            .to_string_lossy()
            .into_owned()
    }

    fn commit(&self, message: &str, files: &[(&str, &str)]) -> git2::Oid {
        for (path, content) in files {
            let full = self.path().join(path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("a fixture directory");
            }
            std::fs::write(full, content).expect("a fixture file");
        }
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let parent = self
            .repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
    }

    /// Create an existing linked worktree on its own branch at `at`.
    fn link_worktree(&self, name: &str, at: git2::Oid) -> (TempDir, PathBuf) {
        let checkout = TempDir::new().expect("a temporary checkout directory");
        let linked = checkout.path().join(name);
        let commit = self
            .repository
            .find_commit(at)
            .expect("the worktree's commit");
        self.repository
            .branch(name, &commit, false)
            .expect("a branch for the linked worktree");
        let reference = self
            .repository
            .find_reference(&format!("refs/heads/{name}"))
            .expect("the linked branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        self.repository
            .worktree(name, &linked, Some(&options))
            .expect("create a linked worktree");
        (checkout, linked)
    }

    /// Record a cached remote-tracking ref at `oid`.
    fn cache_remote_ref(&self, name: &str, oid: git2::Oid) {
        self.repository
            .reference(
                &format!("refs/remotes/origin/{name}"),
                oid,
                false,
                "a cached remote ref",
            )
            .expect("a cached remote-tracking ref");
    }

    fn head(&self, at: &Path) -> git2::Oid {
        git2::Repository::open(at)
            .expect("the checkout")
            .head()
            .expect("a head")
            .target()
            .expect("a head target")
    }

    fn refs(&self) -> Vec<(String, git2::Oid)> {
        let mut refs: Vec<(String, git2::Oid)> = self
            .repository
            .references()
            .expect("refs")
            .map(|reference| {
                let reference = reference.expect("a reference");
                (
                    reference.name().unwrap_or("").to_owned(),
                    reference.target().unwrap_or(git2::Oid::ZERO_SHA1),
                )
            })
            .collect();
        refs.sort();
        refs
    }

    fn index_bytes(&self, at: &Path) -> Vec<u8> {
        std::fs::read(
            git2::Repository::open(at)
                .expect("the checkout")
                .path()
                .join("index"),
        )
        .expect("the index")
    }

    fn worktree_bytes(&self, at: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect(at, at, &mut files);
        files.sort();
        files
    }
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else if let Ok(bytes) = std::fs::read(&path) {
            files.push((
                path.strip_prefix(root)
                    .expect("a relative path")
                    .to_path_buf(),
                bytes,
            ));
        }
    }
}

/// A repository with three commits on `main`.
fn history_fixture() -> (Fixture, [git2::Oid; 3]) {
    let fixture = Fixture::empty();
    let root = fixture.commit(
        "Open the workspace\n\nAdd the manifest and the first window.",
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"crates/proofread\"]\n",
            ),
            ("notes.txt", "alpha\nbeta\n"),
        ],
    );
    let second = fixture.commit(
        "Split the workspace",
        &[(
            "src/view.rs",
            "//! The production view.\npub const HISTORY_MIN_WIDTH: f32 = 15.0;\n",
        )],
    );
    let head = fixture.commit(
        "Add the diff region",
        &[(
            "src/detail.rs",
            "pub fn render() -> &'static str {\n    \"diff\"\n}\n",
        )],
    );
    (fixture, [root, second, head])
}

/// Initialise an unrelated repository at `path` with one commit.
///
/// Used to prove that a worktree path replaced by another repository is never
/// adopted as part of the repository the reviewer is browsing.
fn unrelated_repository_at(path: &Path, branch: &str, subject: &str, file: &str) {
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(branch);
    let repository = git2::Repository::init_opts(path, &options).expect("an unrelated repository");
    std::fs::write(path.join(file), "another repository\n").expect("a file");
    let signature = git2::Signature::new(
        "Mallory",
        "mallory@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let mut index = repository.index().expect("an index");
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .expect("stage");
    let tree_id = index.write_tree().expect("a tree");
    index.write().expect("write the index");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository
        .commit(Some("HEAD"), &signature, &signature, subject, &tree, &[])
        .expect("an unrelated commit");
}

fn open_proofread(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    handle
}

/// Open `path` through the production command, its path field, and its Open button.
fn open_repository(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &Path) {
    window.render_frame(cx);
    support::run_command(window, cx, "switch repository");
    window.render_frame(cx);
    support::click_picker_input(window, cx);
    window.input(path.to_string_lossy().as_ref(), cx);
    window.click("proofread-repository-open", cx);
}

/// Run queued foreground work until `done` observes the expected state.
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
    let diagnostics = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let ids = [
                "proofread-context",
                "proofread-titlebar-repository",
                "proofread-repository-head",
                "proofread-navigation-problem",
                "proofread-picker-search",
                "proofread-repository-unusable",
            ];
            let markers: Vec<String> = ids
                .iter()
                .map(|id| {
                    window.try_find(*id).map_or_else(
                        || format!("{id}(absent)"),
                        |element| format!("{id}({:?})", element.label().unwrap_or_default()),
                    )
                })
                .collect();
            format!(
                "markers={markers:?} rows={}",
                window.find_all_by_role(Role::ListItem).len()
            )
        })
        .unwrap_or_else(|error| format!("window gone: {error}"));
    panic!("the workspace did not reach the expected state within 30 s: {diagnostics}");
}

fn visible_label(window: &gpui_kit::Window, label: &str) -> bool {
    support::find_all_by_name(window, label)
        .iter()
        .any(|element| element.visible())
}

fn row_count(window: &gpui_kit::Window) -> usize {
    window.find_all_by_role(Role::ListItem).len()
}

fn open_worktree_picker(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.press("ctrl-shift-w", cx);
    window.render_frame(cx);
}

/// A repository with a second branch and a cached remote branch behind `main`,
/// and a linked worktree on its own branch at the first commit.
fn sidebar_fixture() -> (Fixture, TempDir, PathBuf) {
    let (fixture, [root, second, _]) = history_fixture();
    {
        let commit = fixture
            .repository
            .find_commit(root)
            .expect("the root commit");
        fixture
            .repository
            .branch("topic", &commit, false)
            .expect("a second local branch");
    }
    fixture.cache_remote_ref("release", second);
    let (keep, linked) = fixture.link_worktree("side", root);
    (fixture, keep, linked)
}

fn open_sidebar_fixture(cx: &mut TestAppContext, fixture: &Fixture) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        row_count(window) == 3 && window.try_find("proofread-sidebar-worktree/side").is_some()
    });
    handle
}

#[gpui_kit::test]
fn the_sidebar_lists_the_histories_the_repository_can_show(cx: &mut TestAppContext) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-sidebar-all-commits").is_none(),
            "the sidebar no longer has a row that scopes the list"
        );
        assert_eq!(
            window.find("proofread-sidebar-ref/refs/heads/main").label(),
            Some("main · checked out")
        );
        assert_eq!(
            window
                .find("proofread-sidebar-ref/refs/heads/topic")
                .label(),
            Some("topic"),
            "every local branch is listed"
        );
        assert_eq!(
            window.find("proofread-sidebar-remote/origin").label(),
            Some("origin · 1"),
            "a remote is listed with how many branches it holds, as a numeral"
        );
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/remotes/origin/release")
                .is_none(),
            "a remote's branches wait until it is opened"
        );
        assert_eq!(
            window.find("proofread-sidebar-remote/origin").expanded(),
            Some(false)
        );
        window.click("proofread-sidebar-remote/origin", cx);
        window.render_frame(cx);
        assert_eq!(
            window
                .find("proofread-sidebar-ref/refs/remotes/origin/release")
                .label(),
            Some("release"),
            "opening the remote lists its cached branches"
        );
        assert!(
            window
                .find(format!(
                    "proofread-sidebar-worktree/{}",
                    fixture.display_name()
                ))
                .label()
                .is_some_and(|label| label.ends_with("this window")),
            "the worktree this window shows says so"
        );
        assert!(window.try_find("proofread-sidebar-worktree/side").is_some());
    })
    .expect("read the sidebar");
}

/// Whether the commit list marks the commit `oid` as the selected row.
fn commit_selected(window: &gpui_kit::Window, oid: git2::Oid) -> bool {
    window
        .try_find(history_identity::commit_row(
            &proofread_review::ComparisonId::new(format!("git/{oid}")),
        ))
        .is_some_and(|row| row.selected() == Some(true))
}

fn ref_oid(fixture: &Fixture, name: &str) -> git2::Oid {
    fixture
        .refs()
        .into_iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, oid)| oid)
        .expect("the ref exists")
}

#[gpui_kit::test]
fn choosing_a_sidebar_row_reveals_that_tip_in_the_whole_graph_and_leaves_the_repository_alone(
    cx: &mut TestAppContext,
) {
    let (fixture, _keep, linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);
    let refs = fixture.refs();
    let head = fixture.head(fixture.path());
    let index = fixture.index_bytes(fixture.path());
    let files = fixture.worktree_bytes(fixture.path());
    let linked_files = fixture.worktree_bytes(&linked);
    let topic = ref_oid(&fixture, "refs/heads/topic");
    let release = ref_oid(&fixture, "refs/remotes/origin/release");

    cx.update_window(handle, |_, window, cx| {
        assert!(support::no_ref_marked(window));
        window.click("proofread-sidebar-ref/refs/heads/topic", cx);
    })
    .expect("choose a branch");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/topic") && commit_selected(window, topic)
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            row_count(window),
            3,
            "the other branches' commits stay listed: choosing a branch does not scope"
        );
        assert!(
            !support::is_inspecting(window, "refs/heads/main"),
            "one row is marked at a time"
        );
    })
    .expect("read the choice");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-sidebar-remote/origin", cx);
        window.render_frame(cx);
        window.click("proofread-sidebar-ref/refs/remotes/origin/release", cx);
    })
    .expect("choose a cached remote branch");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/release")
            && commit_selected(window, release)
    });
    cx.update_window(handle, |_, window, _| assert_eq!(row_count(window), 3))
        .expect("the whole graph is still listed");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-sidebar-ref/refs/heads/main", cx);
    })
    .expect("choose the checked-out branch");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/main") && commit_selected(window, head)
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-sidebar-worktree/side", cx);
    })
    .expect("choose another worktree");
    settle_until(cx, handle, |window| {
        support::worktree_is_current(window, "side")
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            !support::worktree_is_current(window, &fixture.display_name()),
            "one worktree is selected at a time"
        );
    })
    .expect("read the choice");

    assert_eq!(fixture.refs(), refs, "no ref moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head,
        "nothing was checked out"
    );
    assert_eq!(fixture.index_bytes(fixture.path()), index);
    assert_eq!(fixture.worktree_bytes(fixture.path()), files);
    assert_eq!(fixture.worktree_bytes(&linked), linked_files);
}

#[gpui_kit::test]
fn the_keyboard_reaches_the_sidebar_and_reveals_a_tip(cx: &mut TestAppContext) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);
    let topic = ref_oid(&fixture, "refs/heads/topic");
    let head = fixture.head(fixture.path());

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Shift-Tab from the list column reaches the sidebar.
        window.press("shift-tab", cx);
        assert_eq!(window.find("proofread-sidebar").focused(), Some(true));
        window.render_frame(cx);
        // The branches are listed checked-out first, then by name: main, side,
        // topic. The cursor starts on main.
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .expect("reveal a branch by keyboard");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/topic") && commit_selected(window, topic)
    });

    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-sidebar").focused(),
            Some(true),
            "the keyboard stays in the sidebar after a choice"
        );
        assert_eq!(row_count(window), 3, "the list is not scoped");
        window.press("home", cx);
        window.press("enter", cx);
    })
    .expect("reveal the checked-out branch by keyboard");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/main") && commit_selected(window, head)
    });

    // Right opens the remote under the cursor and Left closes it.
    cx.update_window(handle, |_, window, cx| {
        // main, side, topic, then the origin remote.
        for _ in 0..3 {
            window.press("down", cx);
        }
        window.press("right", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/remotes/origin/release")
                .is_some(),
            "Right opens the remote"
        );
        window.press("left", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/remotes/origin/release")
                .is_none(),
            "Left closes it"
        );
    })
    .expect("open and close a remote by keyboard");
}

#[gpui_kit::test]
fn ctrl_k_opens_the_command_palette_and_escape_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("shift-tab", cx);
        assert_eq!(window.find("proofread-sidebar").focused(), Some(true));
        assert!(window.try_find("proofread-picker").is_none());

        window.press("ctrl-k", cx);
        window.render_frame(cx);
        assert!(
            window.find("proofread-picker").visible(),
            "Ctrl+K opens the palette from the sidebar"
        );
        assert!(
            support::picker_input(window).is_some_and(|input| input.focused() == Some(true)),
            "the palette's query field has the keyboard"
        );

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_none());
        assert_eq!(
            window.find("proofread-sidebar").focused(),
            Some(true),
            "Esc returns the keyboard to where it was"
        );
    })
    .expect("open and close the palette by keyboard");
}

#[gpui_kit::test]
fn the_palette_lists_commands_by_task_with_their_keys_and_typing_filters_them(
    cx: &mut TestAppContext,
) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("ctrl-k", cx);
        window.render_frame(cx);

        // The commands that were buttons in the title bar, and the two that were
        // reachable by chord only, are listed with the keys they already have.
        for (id, name) in [
            ("review-pull-request", "Review pull request… · Ctrl+Shift+P"),
            ("compare-branches", "Compare branches… · Ctrl+Shift+D"),
            ("check-out-branch", "Check out branch… · Ctrl+Shift+C"),
            ("inspect-ref", "Inspect ref… · Ctrl+Shift+B"),
            ("choose-worktree", "Choose worktree… · Ctrl+Shift+W"),
            ("open-repository", "Open repository… · Ctrl+O"),
            (
                "toggle-sidebar",
                "Show or hide the repository sidebar · Ctrl+B",
            ),
            // A command without a key is listed by name alone.
            ("open-sample", "Open sample review"),
            ("plugins", "Plugins…"),
        ] {
            let row = window.find(format!("proofread-command/{id}"));
            assert_eq!(row.label(), Some(name), "{id}");
        }

        // Typing filters the list; the other commands leave it.
        window.input("worktree", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-command/choose-worktree")
                .is_some()
        );
        assert!(
            window.try_find("proofread-command/open-sample").is_none(),
            "a command that does not match is not listed"
        );

        // Enter runs the highlighted command: the worktree chooser opens in the
        // place of the palette.
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .expect("filter the palette and run a command");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/side").is_some()
    });
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn the_palette_lists_toggle_inspector_with_the_kits_key_and_choosing_it_toggles_the_inspector(
    cx: &mut TestAppContext,
) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !window.is_inspector_picking(cx),
            "the inspector starts closed"
        );
        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.input("inspector", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-command/toggle-inspector").label(),
            Some("Toggle inspector · Ctrl+Shift+I"),
            "listed with the key the Kit binds"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            window.is_inspector_picking(cx),
            "choosing it opens the inspector"
        );

        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.input("inspector", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            !window.is_inspector_picking(cx),
            "choosing it again closes it"
        );
    })
    .expect("toggle the inspector from the palette");
}

#[gpui_kit::test]
fn the_review_picker_starts_a_review_through_the_pickers_the_palette_uses(cx: &mut TestAppContext) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Both starting actions are in the title bar's review picker; the
        // sidebar keeps only the repository.
        assert!(
            window
                .try_find("proofread-sidebar-compare-branches")
                .is_none()
        );
        window.click("proofread-review-switch", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-review-start/pull-request")
                .is_some()
        );
        assert!(window.try_find("proofread-review-start/branches").is_some());

        // "Review a pull request by its address…" asks for a link in the
        // picker, and says in words what it takes while the field is empty and
        // once it holds text.
        window.click("proofread-review-start/pull-request", cx);
    })
    .expect("choose to review a pull request by its address");
    // The address picker opens once the review picker has closed.
    settle_until(cx, handle, |window| {
        support::picker_input(window).is_some_and(|input| input.focused() == Some(true))
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-picker-empty").label(),
            Some("Paste the link to a pull request. No local clone is needed.")
        );
        window.input("https://example.test/pull/1", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-picker-empty").label(),
            Some("Press Enter to review this pull request.")
        );
        // Esc clears the field, then closes the picker.
        window.press("escape", cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_none());

        // "Compare any two branches…" opens the target picker.
        support::start_comparison(window, cx);
    })
    .expect("start reviews from the review picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-branch-target/refs/heads/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("proofread-picker").is_none());
    })
    .expect("close the picker");
}

#[gpui_kit::test]
fn the_title_bar_names_the_repository_and_the_sidebar_the_worktree_and_checked_out_branch(
    cx: &mut TestAppContext,
) {
    let (fixture, _commits) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/main")
            .is_some()
            && window
                .try_find(format!(
                    "proofread-sidebar-worktree/{}",
                    fixture.display_name()
                ))
                .is_some()
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-titlebar-repository").label(),
            Some(fixture.display_name().as_str()),
            "the title bar names the repository"
        );
        assert!(
            support::worktree_is_current(window, &fixture.display_name()),
            "the sidebar marks the active worktree as selected"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the sidebar states the branch actually checked out"
        );
        assert_eq!(
            window.find("proofread-sidebar-ref/refs/heads/main").label(),
            Some("main · checked out")
        );
        assert!(
            support::no_ref_marked(window),
            "no ref is inspected: the whole graph is shown"
        );
        for gone in [
            "proofread-crumb-worktree",
            "proofread-inspect-ref",
            "proofread-repository-inspected",
            "proofread-stop-inspecting",
        ] {
            assert!(
                window.try_find(gone).is_none(),
                "{gone} is no longer in the title bar"
            );
        }
    })
    .expect("render the breadcrumb");
}

#[gpui_kit::test]
fn switching_to_an_existing_worktree_opens_its_review_context_without_moving_anything(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let linked_head_before = fixture.head(&linked);
    let index_before = fixture.index_bytes(fixture.path());
    let linked_index_before = fixture.index_bytes(&linked);
    let worktree_before = fixture.worktree_bytes(fixture.path());
    let linked_before = fixture.worktree_bytes(&linked);

    let main_row = format!("proofread-worktree/{}", fixture.display_name());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        open_worktree_picker(window, cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find(main_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find(main_row.clone()).checked(),
            Some(true),
            "the active worktree is marked in the picker"
        );
        assert_eq!(
            window.find("proofread-worktree/review").checked(),
            Some(false),
            "a worktree the workspace is not showing is not marked"
        );
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the linked worktree");

    settle_until(cx, handle, |window| {
        window.find("proofread-repository-head").label() == Some("branch review")
    });
    // The default history is every available tip of the shared repository, so
    // the union of commits is unchanged; what changed is the checkout being
    // reviewed.
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::worktree_is_current(window, "review"),
            "the breadcrumb names the checkout that is now active"
        );
        assert_eq!(
            window.find("proofread-titlebar-repository").label(),
            Some(fixture.display_name().as_str()),
            "both checkouts remain one repository"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch review"),
            "the linked checkout's own branch is stated"
        );
        assert!(
            support::picker_input(window).is_none(),
            "choosing a destination closes the picker"
        );
    })
    .expect("render the switched context");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "the main checkout's HEAD is unchanged"
    );
    assert_eq!(
        fixture.head(&linked),
        linked_head_before,
        "the linked checkout's HEAD is unchanged"
    );
    assert_eq!(
        fixture.index_bytes(fixture.path()),
        index_before,
        "the main index is unchanged"
    );
    assert_eq!(
        fixture.index_bytes(&linked),
        linked_index_before,
        "the linked index is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(fixture.path()),
        worktree_before,
        "no file in the main checkout was touched"
    );
    assert_eq!(
        fixture.worktree_bytes(&linked),
        linked_before,
        "no file in the linked checkout was touched"
    );
}

#[gpui_kit::test]
fn inspecting_a_cached_remote_ref_navigates_its_history_and_leaves_the_branch_checked_out(
    cx: &mut TestAppContext,
) {
    let (fixture, [root, _, head]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let worktree_before = fixture.worktree_bytes(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let row = window.find("proofread-ref/refs/remotes/origin/topic");
        assert_eq!(
            row.label(),
            Some(
                format!(
                    "Inspect origin/topic · {} · cached remote ref",
                    &root.to_string()[..7]
                )
                .as_str()
            ),
            "the picker row names the navigation, not a checkout"
        );
        window.click("proofread-ref/refs/remotes/origin/topic", cx);
    })
    .expect("inspect the cached remote ref");

    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/topic")
    });
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the checkout's own branch is still stated separately"
        );
        assert_eq!(
            window
                .find(history_identity::commit_row(
                    &proofread_review::ComparisonId::new(format!("git/{root}"))
                ))
                .selected(),
            Some(true),
            "the inspected ref's tip is the selected commit"
        );
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Open the workspace")
        );

        // Revealing a tip from the sidebar leaves the scope again.
        window.click("proofread-sidebar-ref/refs/heads/main", cx);
    })
    .expect("return to the checked-out branch");
    settle_until(cx, handle, |window| {
        row_count(window) == 3 && support::is_inspecting(window, "refs/heads/main")
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            !support::is_inspecting(window, "refs/remotes/origin/topic"),
            "the scoped ref is no longer marked"
        );
        assert_eq!(
            window
                .find(history_identity::commit_row(
                    &proofread_review::ComparisonId::new(format!("git/{head}"))
                ))
                .selected(),
            Some(true),
            "the revealed branch's tip is the selected commit"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
    })
    .expect("the checkout's history is back");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(fixture.path()),
        worktree_before,
        "no working file was touched"
    );
}

#[gpui_kit::test]
fn clicking_this_windows_worktree_reveals_the_checked_out_branch_tip(cx: &mut TestAppContext) {
    let (fixture, [root, _, head]) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    let worktree = format!("proofread-sidebar-worktree/{}", fixture.display_name());
    settle_until(cx, handle, |window| {
        window.try_find(worktree.clone()).is_some()
    });

    // Read an older commit first, so the tip is not already the selection.
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_review::ComparisonId::new(format!(
                "git/{root}"
            ))),
            cx,
        );
    })
    .expect("select the first commit");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(!support::is_inspecting(window, "refs/heads/main"));
        window.click(worktree.clone(), cx);
    })
    .expect("click this window's worktree");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/main")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window
                .find(history_identity::commit_row(
                    &proofread_review::ComparisonId::new(format!("git/{head}"))
                ))
                .selected(),
            Some(true),
            "the checked-out branch's tip is selected"
        );
    })
    .expect("the tip is revealed");
}

#[gpui_kit::test]
fn a_missing_worktree_is_reported_and_the_current_checkout_stays_usable(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        open_worktree_picker(window, cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        let missing = window.find("proofread-worktree/review");
        let label = missing.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("unavailable"),
            "the picker says the checkout cannot be opened: {label}"
        );
        window.click("proofread-worktree/review", cx);
    })
    .expect("try the missing worktree");

    settle_until(cx, handle, |window| {
        window.try_find("proofread-navigation-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let problem = window.find("proofread-navigation-problem");
        assert_eq!(problem.role(), Some(Role::Alert));
        let label = problem.label().unwrap_or_default().to_owned();
        assert!(
            label.contains("review"),
            "the failure names the checkout that could not be opened: {label}"
        );
        assert_eq!(
            row_count(window),
            3,
            "the current checkout's history remains usable"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the failed switch did not replace the active context"
        );
        assert!(
            support::worktree_is_current(window, &fixture.display_name()),
            "the active worktree is still the same one"
        );
    })
    .expect("the preserved context");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD is unchanged"
    );
}

#[gpui_kit::test]
fn closing_a_picker_restores_focus_and_keeps_the_selected_context_marked(cx: &mut TestAppContext) {
    let (fixture, [root, _, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-list-column", cx);
        assert_eq!(window.find("proofread-list-column").focused(), Some(true));
        // The picker is reachable from the keyboard wherever focus sits.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window)
                .expect("picker query")
                .visible()
        );
    })
    .expect("open the worktree picker from the keyboard");
    let main_row = format!("proofread-worktree/{}", fixture.display_name());
    settle_until(cx, handle, |window| {
        window.try_find(main_row.clone()).is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find(main_row.clone()).checked(),
            Some(true),
            "the active worktree is marked in the picker"
        );
        window.press("escape", cx);
    })
    .expect("dismiss the picker");
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "dismissing the picker returns focus to the region that opened it"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the selected context did not change"
        );
        let first_row = window.find(history_identity::commit_row(
            &proofread_review::ComparisonId::new(format!(
                "git/{}",
                fixture.repository.head().unwrap().target().unwrap()
            )),
        ));
        assert_eq!(
            first_row.selected(),
            Some(true),
            "the persistent selection is still marked"
        );
    })
    .expect("the restored workspace");

    // The same picker is a keyboard path: the command opens it from wherever
    // focus sits, and Escape dismisses it back to the region that opened it.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window).is_some(),
            "the ref picker opens from the keyboard"
        );
        window.press("escape", cx);
    })
    .expect("open and dismiss the ref picker from the keyboard");
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "dismissing the keyboard-opened picker restores focus"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "opening a picker changes nothing until a destination is chosen"
        );
    })
    .expect("the restored workspace after the keyboard picker");
}

#[gpui_kit::test]
fn changing_ref_clears_the_previous_comparison_before_the_new_one_is_ready(
    cx: &mut TestAppContext,
) {
    let (fixture, [root, second, _]) = history_fixture();
    fixture.cache_remote_ref("one", root);
    fixture.cache_remote_ref("two", second);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    settle_until(cx, handle, |window| {
        window.try_find("proofread-commit-subject").is_some()
    });

    // Inspect the first ref, then ask for the second before the first result
    // can be shown: only the current request may reach the detail region.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/one")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/one", cx);
    })
    .expect("inspect the first ref");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/one")
    });
    settle_until(cx, handle, |window| row_count(window) == 1);

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker from the keyboard");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/two")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/two", cx);
    })
    .expect("inspect the second ref");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/two")
    });
    cx.update_window(handle, |_, window, _| {
        // The detail region never pairs the newly inspected ref with the
        // abandoned ref's commit: it is either cleared while the new history is
        // read, or already showing the new ref's own tip.
        let subject = window
            .try_find("proofread-commit-subject")
            .and_then(|element| element.label().map(str::to_owned));
        assert!(
            subject.as_deref() != Some("Open the workspace"),
            "the abandoned ref's comparison no longer describes the detail region: {subject:?}"
        );
    })
    .expect("the cleared detail region");
    settle_until(cx, handle, |window| row_count(window) == 2);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Split the workspace"),
            "the current ref's tip is shown"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
    })
    .expect("the current ref's context");
}

#[gpui_kit::test]
fn a_detached_head_is_stated_beside_the_ref_being_inspected(cx: &mut TestAppContext) {
    let (fixture, [root, second, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    fixture
        .repository
        .set_head_detached(second)
        .expect("detach the fixture HEAD");
    support::match_files_to_head(&fixture.repository);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some(format!("detached at {}", &second.to_string()[..7]).as_str()),
            "a detached checkout says so instead of naming a branch"
        );
    })
    .expect("the detached checkout");

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/topic", cx);
    })
    .expect("inspect the cached remote ref");
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some(format!("detached at {}", &second.to_string()[..7]).as_str()),
            "the detached checkout stays stated while a ref is inspected"
        );
        assert!(support::is_inspecting(window, "refs/remotes/origin/topic"));
    })
    .expect("the detached context");
}

#[gpui_kit::test]
fn the_repository_picker_searches_repositories_opened_in_this_session(cx: &mut TestAppContext) {
    let (first, _commits) = history_fixture();
    let second = Fixture::empty();
    second.commit("Another repository", &[("README.md", "# Another\n")]);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, first.path());
    })
    .expect("open the first repository");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-o", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(second.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the second repository");
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-titlebar-repository").label(),
            Some(second.display_name().as_str())
        );
    })
    .expect("the second repository");

    // Both repositories are offered by name; typing narrows the picker to the
    // first one, and choosing that row returns to it without retyping a path.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-repository-switch", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(first.display_name().as_str(), cx);
        window.render_frame(cx);
        assert_eq!(
            support::picker_input(window).expect("picker query").value(),
            Some(first.display_name().as_str())
        );
    })
    .expect("search the first repository by name");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(format!("proofread-repository/{}", second.path().display()))
                .is_none()
        );
        support::assert_highlighted(
            window,
            &format!("proofread-repository/{}", first.path().display()),
        );
        window.press("enter", cx);
    })
    .expect("confirm the first repository by name");
    settle_until(cx, handle, |window| {
        window.find("proofread-titlebar-repository").label() == Some(first.display_name().as_str())
    });
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the reopened repository's checkout is stated"
        );
    })
    .expect("the first repository again");
}

#[gpui_kit::test]
fn an_explicitly_chosen_ref_is_stated_even_at_the_checked_out_commit(cx: &mut TestAppContext) {
    let (fixture, [_, _, head]) = history_fixture();
    fixture.cache_remote_ref("main", head);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert!(
            support::no_ref_marked(window),
            "opening a repository with a remote ref on the checked-out commit inspects nothing"
        );
    })
    .expect("no phantom inspection");

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
    })
    .expect("open the ref picker");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/main")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-ref/refs/remotes/origin/main", cx);
    })
    .expect("choose the cached ref at the same commit");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/main")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the actual branch stays stated separately"
        );
        assert_eq!(
            row_count(window),
            3,
            "the explicit scope's own history is shown"
        );
    })
    .expect("the explicit same-commit inspection");
}

#[gpui_kit::test]
fn keyboard_search_confirms_the_matching_worktree(cx: &mut TestAppContext) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let linked_head_before = fixture.head(&linked);
    let bytes_before = fixture.worktree_bytes(&linked);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .unwrap();
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-list-column", cx);
        window.press("ctrl-shift-w", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::picker_input(window)
                .expect("picker query")
                .focused(),
            Some(true)
        );
        window.input("review", cx);
    })
    .unwrap();
    // Subscriptions are deferred: leave the window update before asserting.
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            support::picker_input(window).expect("picker query").value(),
            Some("review")
        );
        assert!(
            window
                .try_find(format!("proofread-worktree/{}", fixture.display_name()))
                .is_none(),
            "typing removes the nonmatching main checkout"
        );
        support::assert_highlighted(window, "proofread-worktree/review");
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        support::worktree_is_current(window, "review")
    });
    settle_until(cx, handle, |window| row_count(window) == 3);
    assert_eq!(fixture.refs(), refs_before);
    assert_eq!(fixture.head(fixture.path()), head_before);
    assert_eq!(fixture.head(&linked), linked_head_before);
    assert_eq!(fixture.worktree_bytes(&linked), bytes_before);
}

#[gpui_kit::test]
fn keyboard_search_inspects_the_matching_cached_ref_not_head(cx: &mut TestAppContext) {
    let (fixture, [root, _, head]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    fixture.cache_remote_ref("main", head);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .unwrap();
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        assert!(support::no_ref_marked(window));
        window.press("ctrl-shift-b", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            support::picker_input(window)
                .expect("picker query")
                .focused(),
            Some(true)
        );
        window.input("origin/topic", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("proofread-ref-head").is_none(),
            "HEAD is not a match for origin/topic"
        );
        assert!(
            window
                .try_find("proofread-ref/refs/remotes/origin/main")
                .is_none()
        );
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/topic");
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/topic")
    });
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Open the workspace")
        );
    })
    .unwrap();
    assert_eq!(fixture.refs(), refs_before);
    assert_eq!(fixture.head(fixture.path()), head_before);
}

#[gpui_kit::test]
fn keyboard_picker_moves_the_highlight_and_keeps_same_oid_inspection_explicit(
    cx: &mut TestAppContext,
) {
    let (fixture, [root, _, head]) = history_fixture();
    fixture.cache_remote_ref("main", head);
    fixture.cache_remote_ref("topic", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .unwrap();
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, cx| {
        assert!(support::no_ref_marked(window));
        window.click("proofread-list-column", cx);
        window.press("ctrl-shift-b", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        // Physical key pairs exercise the normal binding/input-handler route.
        for key in ["o", "r", "i", "g", "i", "n"] {
            window.press(key, cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/main");
        window.press("down", cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/topic");
        window.press("up", cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/main");
        // Standard Command clears its query before dismissing the modal.
        window.press("escape", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(support::picker_input(window).unwrap().value(), Some(""));
        window.press("escape", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| support::picker_input(window).is_none());
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(window.find("proofread-list-column").focused(), Some(true));
        window.press("ctrl-shift-b", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| support::picker_input(window).is_some());
    cx.update_window(handle, |_, window, cx| {
        window.input("origin/main", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::assert_highlighted(window, "proofread-ref/refs/remotes/origin/main");
        window.press("enter", cx);
    })
    .unwrap();
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/main")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main")
        );
        assert_eq!(fixture.head(fixture.path()), head);
    })
    .unwrap();
}

#[gpui_kit::test]
fn choosing_a_worktree_that_became_another_repository_keeps_the_current_context(
    cx: &mut TestAppContext,
) {
    let (fixture, [_, second, _]) = history_fixture();
    let (_checkout, linked) = fixture.link_worktree("review", second);
    let refs_before = fixture.refs();
    let head_before = fixture.head(fixture.path());
    let worktree_before = fixture.worktree_bytes(fixture.path());
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    // The catalog lists the linked checkout while it still belongs here.
    cx.update_window(handle, |_, window, cx| {
        // The keyboard command is not affected by the closing overlay.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review").is_some()
    });

    // The path is replaced by an unrelated repository before the stale row is
    // chosen.
    std::fs::remove_dir_all(&linked).expect("remove the linked checkout");
    unrelated_repository_at(&linked, "intruder", "Intruder commit", "intruder.txt");
    let intruder_head = git2::Repository::open(&linked)
        .expect("the replacement repository")
        .head()
        .expect("a head")
        .target()
        .expect("a head target");

    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-worktree/review", cx);
    })
    .expect("choose the stale worktree row");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-navigation-problem").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let notice = window
            .find("proofread-navigation-problem")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(
            notice.contains("no longer belongs"),
            "the refusal explains the replaced path: {notice}"
        );
        assert_eq!(
            row_count(window),
            3,
            "the current checkout's history is still shown"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "the active branch did not change"
        );
        assert_eq!(
            window.find("proofread-titlebar-repository").label(),
            Some(fixture.display_name().as_str())
        );
        assert!(
            !visible_label(window, "Intruder commit"),
            "no commit from the other repository is shown"
        );
    })
    .expect("the preserved context");

    assert_eq!(fixture.refs(), refs_before, "no ref was created or moved");
    assert_eq!(
        fixture.head(fixture.path()),
        head_before,
        "HEAD is unchanged"
    );
    assert_eq!(
        fixture.worktree_bytes(fixture.path()),
        worktree_before,
        "no working file was touched"
    );
    assert_eq!(
        git2::Repository::open(&linked)
            .expect("the replacement repository")
            .head()
            .expect("a head")
            .target(),
        Some(intruder_head),
        "the other repository is unchanged"
    );
}

#[gpui_kit::test]
fn a_separate_git_dir_repository_never_offers_a_neighbouring_repository_as_main(
    cx: &mut TestAppContext,
) {
    let root = TempDir::new().expect("a temporary root");
    let other = root.path().join("other");
    {
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("unrelated");
        let repository =
            git2::Repository::init_opts(&other, &options).expect("an unrelated repository");
        let signature = git2::Signature::new(
            "Mallory",
            "mallory@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let empty = repository
            .treebuilder(None)
            .expect("a tree builder")
            .write()
            .expect("an empty tree");
        let tree = repository.find_tree(empty).expect("tree");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Unrelated repository",
                &tree,
                &[],
            )
            .expect("an unrelated commit");
    }
    let gitdir = other.join("separate-a.gitdir");
    let mut options = git2::RepositoryInitOptions::new();
    options.bare(true).initial_head("main");
    let repository =
        git2::Repository::init_opts(&gitdir, &options).expect("the separate git directory");
    repository
        .config()
        .expect("config")
        .set_bool("core.bare", false)
        .expect("core.bare=false");
    let main = root.path().join("main-a");
    std::fs::create_dir_all(&main).expect("the main checkout");
    std::fs::write(main.join(".git"), format!("gitdir: {}\n", gitdir.display()))
        .expect("the main checkout's .git file");
    let main_repository = git2::Repository::open_ext(
        &main,
        git2::RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&std::ffi::OsStr>(),
    )
    .expect("the main checkout");
    std::fs::write(main.join("notes.txt"), "main checkout\n").expect("a file");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_709_543_520, 60),
    )
    .expect("a signature");
    let mut index = main_repository.index().expect("an index");
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .expect("stage");
    let tree_id = index.write_tree().expect("a tree");
    index.write().expect("write the index");
    let tree = main_repository.find_tree(tree_id).expect("tree");
    main_repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Main checkout",
            &tree,
            &[],
        )
        .expect("a main commit");
    let head = main_repository.head().unwrap().peel_to_commit().unwrap();
    main_repository
        .branch("topic", &head, false)
        .expect("a topic branch");
    let reference = main_repository
        .find_reference("refs/heads/topic")
        .expect("the topic ref");
    let linked = root.path().join("linked-a");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    main_repository
        .worktree("linked-a", &linked, Some(&options))
        .expect("a linked worktree");

    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, &linked);
    })
    .expect("open the linked checkout");
    settle_until(cx, handle, |window| row_count(window) > 0);
    cx.update_window(handle, |_, window, cx| {
        // The keyboard command is not affected by the closing overlay.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/linked-a").is_some()
            || window
                .try_find("proofread-picker-catalog-problem")
                .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-worktree/other").is_none(),
            "the neighbouring repository is not offered as this repository's main checkout"
        );
        let problem = window
            .try_find("proofread-picker-catalog-problem")
            .and_then(|element| element.label().map(str::to_owned))
            .unwrap_or_default();
        assert!(
            problem.contains("main checkout cannot be identified"),
            "the picker explains the missing main checkout: {problem}"
        );
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch topic"),
            "the linked checkout's own branch is stated"
        );
    })
    .expect("the separate-git-dir catalog");
}

#[gpui_kit::test]
fn confirming_head_while_the_catalog_is_loading_leaves_both_pickers_usable(
    cx: &mut TestAppContext,
) {
    // Eight linked checkouts make the catalog read (one open per checkout) much
    // slower than the first history page, so the HEAD confirmation below lands
    // while it is still in flight — the reviewer's reproduction.
    let (fixture, [root, _, head]) = history_fixture();
    let mut checkouts = Vec::new();
    for index in 0..8 {
        let (checkout, path) = fixture.link_worktree(&format!("review{index}"), head);
        checkouts.push((checkout, path));
    }
    fixture.cache_remote_ref("tiny", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");

    // As soon as the first history page is on screen — with the catalog read
    // still outstanding — confirm HEAD in the ref picker.
    settle_until(cx, handle, |window| row_count(window) > 0);
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
        assert!(
            support::picker_input(window).is_some(),
            "the ref picker is reachable while the catalog is still loading"
        );
        assert!(
            window.try_find("proofread-ref-head").is_some(),
            "the default history is offered without the catalog"
        );
        window.press("enter", cx);
    })
    .expect("confirm HEAD during the catalog read");
    // Effects are drained outside the window update before the next assertion.
    cx.run_until_parked();
    settle_until(cx, handle, |window| support::picker_input(window).is_none());

    // The catalog read was neither cancelled nor allowed to go stale: the ref
    // picker filters an actual cached ref.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-b", cx);
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input("origin/tiny", cx);
    })
    .expect("search the ref picker");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-ref/refs/remotes/origin/tiny")
                .is_some(),
            "the catalog's cached ref is offered after confirming HEAD"
        );
        assert!(
            window.try_find("proofread-ref-head").is_none(),
            "the search narrowed the destinations"
        );
        // Confirming closes the picker and inspects the ref through the
        // catalog the in-flight read delivered.
        window.press("enter", cx);
    })
    .expect("confirm the searched ref");
    cx.run_until_parked();
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/tiny")
    });

    cx.update_window(handle, |_, window, cx| {
        // The keyboard command is not affected by the closing overlay.
        window.press("ctrl-shift-w", cx);
        window.render_frame(cx);
    })
    .expect("open the worktree picker");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-worktree/review0").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        for index in 0..8 {
            assert!(
                window
                    .try_find(format!("proofread-worktree/review{index}"))
                    .is_some(),
                "the linked checkout review{index} is listed"
            );
        }
        assert_eq!(
            window.find("proofread-repository-head").label(),
            Some("branch main"),
            "confirming HEAD changed neither the scope nor the checkout"
        );
        assert!(
            window.try_find("proofread-picker-empty-worktree").is_none(),
            "the worktree picker is not stuck in its loading state"
        );
    })
    .expect("the catalog arrived");

    assert!(checkouts.iter().all(|(_, path)| path.exists()));
}

/// The local chrome keeps its controls inside the band at the sizes it targets.
fn assert_chrome_fits(window: &gpui_kit::Window, context: &str) {
    let band = window.find("proofread-titlebar").bounds();
    let ids = [
        "proofread-sidebar-toggle",
        "proofread-titlebar-repository",
        "proofread-commands",
    ];
    for id in ids {
        let target = window.find(id);
        assert!(target.visible(), "{context}: {id} is visible");
        let bounds = target.bounds();
        assert!(
            bounds.left() >= band.left() - px(1.) && bounds.right() <= band.right() + px(1.),
            "{context}: {id} stays inside the chrome band: {bounds:?} in {band:?}"
        );
        assert!(
            bounds.size.width > px(0.),
            "{context}: {id} keeps a readable width"
        );
    }
    assert!(
        window.find("proofread-sidebar").visible()
            && window.find("proofread-list-column").visible()
            && window.find("proofread-main-area").visible(),
        "{context}: the title bar does not consume a region"
    );
}

#[gpui_kit::test]
fn the_title_bar_and_every_region_fit_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let (fixture, [root, _, _]) = history_fixture();
    fixture.cache_remote_ref("topic", root);
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == 3);

    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // The narrow window collapses the sidebar; the reviewer brings it back
        // and every region still fits.
        support::show_sidebar(window, cx);
        assert_chrome_fits(window, "minimum window");
    })
    .expect("the minimum window without an inspection");

    // Inspect a cached ref from the sidebar, then exercise the same bounds at
    // both sizes.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-sidebar-remote/origin", cx);
        window.render_frame(cx);
    })
    .expect("open the remote");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/remotes/origin/topic")
            .is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-sidebar-ref/refs/remotes/origin/topic", cx);
    })
    .expect("inspect the cached ref");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/remotes/origin/topic")
    });

    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_chrome_fits(window, "minimum window with an inspected ref");
    })
    .expect("the minimum window while inspecting");

    let zoomed = cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(20.));
        proofread::min_window_size(cx)
    });
    assert_eq!(
        zoomed,
        gpui_kit::size(px(1140.), px(700.)),
        "20 px rem makes the 57x35 rem minimum 1140x700"
    );
    cx.simulate_window_resize(handle, zoomed);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_chrome_fits(window, "minimum at 20px rem while inspecting");
    })
    .expect("the zoomed window while inspecting");
}

#[gpui_kit::test]
fn the_way_of_reading_stays_while_the_history_moves_from_commit_to_commit(cx: &mut TestAppContext) {
    let (fixture, [root, _second, head]) = history_fixture();
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-file-indicator")
            .is_some_and(|indicator| indicator.label() == Some("File 1 of 1"))
    });
    let shown = |window: &gpui_kit::Window, path: &str| {
        !window
            .find_all_by_label(&format!("Collapse {path}"))
            .is_empty()
    };
    cx.update_window(handle, |_, window, cx| {
        assert!(shown(window, "src/detail.rs"), "the newest commit's file");
        support::read_single_file(window, cx);
        support::choose_reading(window, cx, "proofread-diff-layout-split");
        window.render_frame(cx);
    })
    .expect("choose one file at a time and a split diff");

    // The older commit is its own stack, read the way the reviewer chose, and
    // its position starts at its first file.
    cx.update_window(handle, |_, window, cx| {
        window.click(
            history_identity::commit_row(&proofread_review::ComparisonId::new(format!(
                "git/{root}"
            ))),
            cx,
        );
    })
    .expect("choose the oldest commit");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-file-indicator")
            .is_some_and(|indicator| indicator.label() == Some("File 1 of 2"))
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            support::is_chosen(window, "proofread-files-view-single")
                && support::is_chosen(window, "proofread-diff-layout-split"),
            "the choices belong to the reviewer, not to a commit"
        );
        assert!(shown(window, "Cargo.toml"));
        assert!(!shown(window, "notes.txt"), "one file at a time");
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        window.render_frame(cx);
        assert!(shown(window, "notes.txt") && !shown(window, "Cargo.toml"));
        window.click(
            history_identity::commit_row(&proofread_review::ComparisonId::new(format!(
                "git/{head}"
            ))),
            cx,
        );
    })
    .expect("step through the stack and return to the newest commit");
    settle_until(cx, handle, |window| shown(window, "src/detail.rs"));
}

// ---------------------------------------------------------------------------
// Every command of the spec's key table is in the palette
// ---------------------------------------------------------------------------

/// Typing a command's task name narrows the palette to its row, whether or not
/// the command can run in this window (the row then says why, in place of its
/// key). The keys themselves are checked against the keymap in the library test
/// `the_keys_of_the_table_are_bound_to_the_commands_that_show_them`.
#[gpui_kit::test]
fn every_command_with_a_key_in_the_table_is_in_the_palette_by_its_task_name(
    cx: &mut TestAppContext,
) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);
    for (id, name) in [
        ("next-change", "Next change"),
        ("previous-change", "Previous change"),
        ("next-file", "Next file"),
        ("previous-file", "Previous file"),
        ("select-previous-line", "Select the previous line"),
        ("select-next-line", "Select the next line"),
        ("extend-selection-up", "Extend the selected lines up"),
        ("extend-selection-down", "Extend the selected lines down"),
        ("mark-reviewed", "Mark the file Reviewed and go to the next"),
        ("unreview", "Remove the Reviewed mark from the file"),
        ("write-line-finding", "Write a finding on the selected line"),
        ("write-file-finding", "Write a finding on the file"),
        (
            "write-comparison-finding",
            "Write a finding on the whole change",
        ),
        ("edit-finding", "Edit the finding on the selected line"),
        ("next-finding", "Go to the next finding"),
        ("next-thread", "Next thread"),
        ("submit-review", "Finish review…"),
        ("handoff", "Agent handoff…"),
        ("run-analyzer", "Run an analyzer…"),
        ("check-for-revisions", "Check for a newer revision"),
        ("follow-file", "Follow the file through history"),
        (
            "switch-branch-comparison",
            "Switch the branch comparison between merge base and tip to tip",
        ),
        ("open-sample", "Open sample review"),
        ("review-pull-request", "Review pull request…"),
        ("compare-branches", "Compare branches…"),
        ("check-out-branch", "Check out branch…"),
        (
            "switch-diff-layout",
            "Switch the diff between unified and split",
        ),
        (
            "switch-files-view",
            "Switch between every file in one scroll and one file at a time",
        ),
        ("verdict-comment", "Verdict: Comment"),
        ("verdict-approve", "Verdict: Approve"),
        ("verdict-request-changes", "Verdict: Request changes"),
        ("go-to-file", "Go to file…"),
        ("toggle-sidebar", "Show or hide the repository sidebar"),
        ("send-review", "Send the review"),
        ("update-review", "Update review…"),
    ] {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("ctrl-k", cx);
            window.render_frame(cx);
            window.input(name, cx);
            window.render_frame(cx);
            let row = window
                .try_find(format!("proofread-command/{id}"))
                .unwrap_or_else(|| panic!("a palette row for {name}"));
            let label = row.label().unwrap_or_default().to_owned();
            assert!(label.starts_with(name), "{id}: {label}");
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

/// Commit on `reference` with `parent`'s tree, at `seconds`: a row of its own
/// in the graph, with nothing to read.
fn commit_on(
    fixture: &Fixture,
    reference: &str,
    parent: git2::Oid,
    subject: &str,
    seconds: i64,
) -> git2::Oid {
    let repository = &fixture.repository;
    let parent = repository.find_commit(parent).expect("the parent");
    let signature = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(seconds, 60),
    )
    .expect("a signature");
    let oid = repository
        .commit(
            None,
            &signature,
            &signature,
            subject,
            &parent.tree().expect("a tree"),
            &[&parent],
        )
        .expect("a commit");
    repository
        .reference(reference, oid, true, "fixture ref")
        .expect("the ref");
    oid
}

/// `main` with three commits and `topic` with one commit of its own on top of
/// the second, and a cached `origin/release` at the root: four rows.
fn eye_fixture() -> (Fixture, git2::Oid) {
    let (fixture, [root, second, _]) = history_fixture();
    let own = commit_on(
        &fixture,
        "refs/heads/topic",
        second,
        "Only on topic",
        1_709_543_400,
    );
    fixture.cache_remote_ref("release", root);
    (fixture, own)
}

fn commit_listed(window: &gpui_kit::Window, oid: git2::Oid) -> bool {
    window
        .try_find(history_identity::commit_row(
            &proofread_review::ComparisonId::new(format!("git/{oid}")),
        ))
        .is_some()
}

fn eye_label(window: &gpui_kit::Window, key: &str) -> Option<String> {
    window
        .try_find(format!("proofread-sidebar-eye/{key}"))
        .and_then(|eye| eye.label().map(str::to_owned))
}

fn open_eye_fixture(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
    cx.update_window(handle, |_, window, cx| open_repository(window, cx, path))
        .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/topic")
            .is_some()
            && row_count(window) > 0
    });
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    let id = id.to_owned();
    cx.update_window(handle, move |_, window, cx| {
        window.render_frame(cx);
        // An eye is drawn while its row is under the pointer: move there first.
        if let Some(key) = id.strip_prefix("proofread-sidebar-eye/") {
            let row = if matches!(key, "branches" | "remotes" | "tags") {
                format!("proofread-sidebar-section/{key}")
            } else if key.ends_with('/') && key.starts_with("refs/heads/") {
                format!("proofread-sidebar-folder/{key}")
            } else {
                format!("proofread-sidebar-ref/{key}")
            };
            if window.try_find(row.clone()).is_some() {
                window.hover(row, cx);
                window.render_frame(cx);
            }
        }
        window.click(id.clone(), cx);
    })
    .expect("click");
}

#[gpui_kit::test]
fn an_eye_hides_the_commits_only_its_ref_reaches_and_shows_them_again(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| row_count(window) == 4);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            eye_label(window, "refs/heads/topic").as_deref(),
            Some("Hide topic")
        );
        assert_eq!(
            eye_label(window, "branches").as_deref(),
            Some("Hide every branch")
        );
    })
    .expect("every ref starts visible");

    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert!(
            !commit_listed(window, own),
            "the commit only topic reaches is hidden"
        );
        assert_eq!(
            eye_label(window, "refs/heads/topic").as_deref(),
            Some("Show topic")
        );
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/heads/topic")
                .is_some(),
            "a hidden branch stays in the sidebar"
        );
    })
    .expect("topic is hidden");

    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| {
        row_count(window) == 4 && commit_listed(window, own)
    });

    // H toggles the eye of the row under the sidebar's cursor: main, then topic.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("shift-tab", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("h", cx);
    })
    .expect("hide topic by keyboard");
    settle_until(cx, handle, |window| {
        row_count(window) == 3
            && eye_label(window, "refs/heads/topic").as_deref() == Some("Show topic")
    });
}

#[gpui_kit::test]
fn hiding_every_ref_says_so_and_show_all_brings_them_back(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| row_count(window) == 4);

    click(cx, handle, "proofread-sidebar-eye/branches");
    settle_until(cx, handle, |window| row_count(window) == 1);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            eye_label(window, "branches").as_deref(),
            Some("Show every branch")
        );
        assert_eq!(
            eye_label(window, "refs/heads/main").as_deref(),
            Some("Show main")
        );
    })
    .expect("only the cached remote's commit is left");
    click(cx, handle, "proofread-sidebar-eye/remotes");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-history-all-hidden").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(row_count(window), 0);
        assert_eq!(
            window.find("proofread-history-all-hidden").label(),
            Some("Every branch, remote and tag is hidden.")
        );
    })
    .expect("the list says why it is empty");

    click(cx, handle, "proofread-history-show-all");
    settle_until(cx, handle, |window| {
        row_count(window) == 4 && commit_listed(window, own)
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            eye_label(window, "branches").as_deref(),
            Some("Hide every branch")
        );
        assert_eq!(
            eye_label(window, "remotes").as_deref(),
            Some("Hide every remote")
        );
    })
    .expect("every eye is on again");
}

#[gpui_kit::test]
fn revealing_a_hidden_ref_shows_it_again_with_a_note(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| row_count(window) == 3);

    click(cx, handle, "proofread-sidebar-ref/refs/heads/topic");
    settle_until(cx, handle, |window| commit_selected(window, own));
    cx.update_window(handle, |_, window, _| {
        assert!(support::is_inspecting(window, "refs/heads/topic"));
        assert_eq!(row_count(window), 4);
        assert_eq!(
            eye_label(window, "refs/heads/topic").as_deref(),
            Some("Hide topic")
        );
        assert_eq!(
            window
                .find("proofread-sidebar-ref/refs/heads/topic")
                .label(),
            Some("topic \u{b7} showing again"),
            "the note sits on the row that was shown again"
        );
        assert!(
            window.try_find("proofread-history-eye-note").is_none(),
            "no note under the list"
        );
    })
    .expect("the hidden branch is shown again and revealed");
}

#[gpui_kit::test]
fn a_hidden_branch_that_its_remote_twin_keeps_in_the_graph_says_so(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    fixture.cache_remote_ref("topic", own);
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window
                .find("proofread-sidebar-ref/refs/heads/topic")
                .label(),
            Some("topic"),
            "a shown branch says nothing of its twin"
        );
    })
    .expect("topic is shown");
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| {
        eye_label(window, "refs/heads/topic").as_deref() == Some("Show topic")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window
                .find("proofread-sidebar-ref/refs/heads/topic")
                .label(),
            Some("topic \u{b7} shown by origin/topic")
        );
        assert_eq!(
            window.find("proofread-sidebar-ref/refs/heads/main").label(),
            Some("main \u{b7} checked out"),
            "a branch that is shown has no hint"
        );
    })
    .expect("the hint");
}

/// Whether an eye is drawn: a hidden eye is still in the tree, for the keyboard
/// and for assistive tools, but not painted.
fn eye_drawn(window: &gpui_kit::Window, key: &str) -> bool {
    window
        .try_find(format!("proofread-sidebar-eye/{key}"))
        .is_some_and(|eye| eye.visible())
}

fn hover(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    let id = id.to_owned();
    cx.update_window(handle, move |_, window, cx| {
        window.render_frame(cx);
        window.hover(id.clone(), cx);
        window.render_frame(cx);
    })
    .expect("hover");
}

#[gpui_kit::test]
fn a_shown_ref_has_its_eye_drawn_only_while_its_row_is_hovered_or_focused(cx: &mut TestAppContext) {
    let (fixture, _own) = eye_fixture();
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| row_count(window) == 4);
    cx.update_window(handle, |_, window, _| {
        for key in ["refs/heads/topic", "refs/heads/main", "branches", "remotes"] {
            assert!(
                !eye_drawn(window, key),
                "{key}: a shown ref's eye is not drawn at rest"
            );
        }
    })
    .expect("no eye at rest");

    hover(cx, handle, "proofread-sidebar-ref/refs/heads/topic");
    cx.update_window(handle, |_, window, _| {
        assert!(eye_drawn(window, "refs/heads/topic"), "hover draws the eye");
        assert!(
            !eye_drawn(window, "refs/heads/main"),
            "only the hovered row's eye is drawn"
        );
    })
    .expect("hovered eye");

    hover(cx, handle, "proofread-sidebar-ref/refs/heads/main");
    cx.update_window(handle, |_, window, _| {
        assert!(!eye_drawn(window, "refs/heads/topic"), "leaving hides it");
        assert!(eye_drawn(window, "refs/heads/main"));
    })
    .expect("the eye follows the pointer");

    // The keyboard cursor draws it too: Shift-Tab to the sidebar, Down to the
    // second row (topic).
    cx.update_window(handle, |_, window, cx| {
        window.hover("proofread-titlebar-repository", cx);
        window.press("shift-tab", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.render_frame(cx);
        assert!(
            eye_drawn(window, "refs/heads/topic"),
            "the row under the keyboard cursor draws its eye"
        );
    })
    .expect("focused eye");

    // A hidden ref keeps its eye drawn, so what is hidden can be seen.
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| row_count(window) == 3);
    hover(cx, handle, "proofread-sidebar-ref/refs/heads/main");
    cx.update_window(handle, |_, window, _| {
        assert!(
            eye_drawn(window, "refs/heads/topic"),
            "a hidden ref's eye is always drawn"
        );
    })
    .expect("hidden eye stays");
}

#[gpui_kit::test]
fn a_heading_whose_refs_are_some_hidden_reads_mixed_and_a_click_shows_all(cx: &mut TestAppContext) {
    let (fixture, _own) = eye_fixture();
    {
        let commit = fixture
            .repository
            .revparse_single("refs/heads/main")
            .expect("main")
            .peel_to_commit()
            .expect("a commit");
        for name in ["b1", "b2", "b3", "b4", "b5"] {
            fixture
                .repository
                .branch(name, &commit, false)
                .expect("a branch");
        }
    }
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/b5")
            .is_some()
    });
    cx.update_window(handle, |_, window, _| {
        let eye = window.find("proofread-sidebar-eye/branches");
        assert_eq!(eye.checked(), Some(true), "every branch is shown");
        assert_eq!(eye.indeterminate(), Some(false));
    })
    .expect("all shown");

    for name in ["topic", "b1", "b2", "b3", "b4", "b5"] {
        hover(
            cx,
            handle,
            &format!("proofread-sidebar-ref/refs/heads/{name}"),
        );
        click(
            cx,
            handle,
            &format!("proofread-sidebar-eye/refs/heads/{name}"),
        );
    }
    settle_until(cx, handle, |window| {
        eye_label(window, "refs/heads/b5").as_deref() == Some("Show b5")
    });
    cx.update_window(handle, |_, window, _| {
        let eye = window.find("proofread-sidebar-eye/branches");
        assert_eq!(eye.indeterminate(), Some(true), "6 of 7 hidden is mixed");
        assert_eq!(eye.checked(), Some(false));
        assert!(eye_drawn(window, "branches"), "a mixed eye is always drawn");
    })
    .expect("mixed");

    hover(cx, handle, "proofread-sidebar-section/branches");
    click(cx, handle, "proofread-sidebar-eye/branches");
    settle_until(cx, handle, |window| {
        eye_label(window, "refs/heads/b5").as_deref() == Some("Hide b5")
    });
    cx.update_window(handle, |_, window, _| {
        let eye = window.find("proofread-sidebar-eye/branches");
        assert_eq!(eye.checked(), Some(true), "one click shows all");
        assert_eq!(eye.indeterminate(), Some(false));
    })
    .expect("all shown again");
}

/// The sidebar never paints a selection fill: the commit list holds the one
/// selected row, and the sidebar says where it came from in text alone.
#[gpui_kit::test]
fn the_revealed_row_and_this_window_carry_no_selection_fill_in_both_themes(
    cx: &mut TestAppContext,
) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);
    click(cx, handle, "proofread-sidebar-ref/refs/heads/topic");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/topic")
    });
    let this_window = format!("proofread-sidebar-worktree/{}", fixture.display_name());
    for dark in [false, true] {
        cx.update(|cx| {
            let appearance = if dark {
                gpui_kit::WindowAppearance::Dark
            } else {
                gpui_kit::WindowAppearance::Light
            };
            gpui_kit::component::Theme::change(appearance, None, cx);
        });
        hover(cx, handle, "proofread-titlebar-repository");
        cx.update_window(handle, |_, window, cx| {
            let theme = if dark { "dark" } else { "light" };
            let active = gpui_kit::component::Theme::global(cx).list_active;
            for id in [
                "proofread-sidebar-ref/refs/heads/topic".to_owned(),
                this_window.clone(),
            ] {
                let row = window.find(id.clone());
                assert_eq!(row.selected(), Some(true), "{id} is still named selected");
                let bounds = row.bounds();
                let painted = support::painted::own_fill_of(window, bounds, 1.5);
                if let Some(fill) = painted {
                    let distance = support::painted::oklab_distance(fill, active);
                    assert!(
                        distance > 0.05,
                        "{theme}: {id} paints the selection fill {fill:?} ({active:?})"
                    );
                }
            }
        })
        .expect("paint the sidebar");
    }
}

/// A reveal from the sidebar pulses the commit row it lands on for a moment,
/// and with reduced motion shows the same tint still instead of fading it.
#[gpui_kit::test]
fn a_reveal_pulses_the_commit_row_briefly_and_holds_still_with_reduced_motion(
    cx: &mut TestAppContext,
) {
    for reduce in [false, true] {
        cx.update(|cx| cx.set_reduce_motion(reduce));
        let (fixture, _keep, _linked) = sidebar_fixture();
        let handle = open_sidebar_fixture(cx, &fixture);
        let topic = fixture
            .repository
            .revparse_single("refs/heads/topic")
            .expect("topic")
            .id();
        let pulses = move |window: &gpui_kit::Window| {
            window
                .try_find(format!("proofread-reveal-pulse/git/{topic}"))
                .is_some()
        };
        click(cx, handle, "proofread-sidebar-ref/refs/heads/topic");
        settle_until(cx, handle, |window| {
            support::is_inspecting(window, "refs/heads/topic")
        });
        cx.update_window(handle, |_, window, _| {
            assert!(pulses(window), "reduce_motion={reduce}: the row pulses");
        })
        .expect("pulse");
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(700));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(!pulses(window), "reduce_motion={reduce}: the pulse ends");
        })
        .expect("pulse over");
    }
}

/// The application state of one test: the workspace file and the plugin
/// directories, outside every repository.
fn state_root() -> TempDir {
    TempDir::new().expect("a temporary state directory")
}

fn open_with_state(cx: &mut TestAppContext, root: &TempDir) -> AnyWindowHandle {
    cx.update(proofread::init);
    let sources =
        proofread::ExtensionSources::at(root.path().join("plugins"), root.path().join("data"));
    let store = proofread::StateStore::at(root.path().join("state/workspace.json"));
    let (handle, _view) = support::open_app(cx, support::Entry::State(sources, Some(store)));
    handle
}

#[gpui_kit::test]
fn eyes_survive_a_restart_and_a_ref_that_is_gone_is_forgotten(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    // A branch hidden by its own name, and deleted before the next start.
    let first = fixture
        .repository
        .revparse_single("refs/heads/topic~2")
        .expect("the first commit")
        .id();
    fixture
        .repository
        .reference("refs/heads/gone", first, false, "a branch to delete")
        .expect("a branch");
    let root = state_root();
    let handle = open_with_state(cx, &root);
    open_eye_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| row_count(window) == 3);
    click(cx, handle, "proofread-sidebar-eye/refs/heads/gone");
    settle_until(cx, handle, |window| {
        eye_label(window, "refs/heads/gone").as_deref() == Some("Show gone")
    });
    cx.run_until_parked();
    let saved = std::fs::read_to_string(root.path().join("state/workspace.json"))
        .expect("the workspace file");
    assert!(saved.contains("refs/heads/gone"), "it was saved: {saved}");
    fixture
        .repository
        .find_reference("refs/heads/gone")
        .expect("the branch")
        .delete()
        .expect("the branch is deleted");

    let mut restarted = cx.new_app();
    let handle = open_with_state(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/topic")
            .is_some()
            && row_count(window) == 3
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert!(!commit_listed(window, own), "topic is still hidden");
            assert_eq!(
                eye_label(window, "refs/heads/topic").as_deref(),
                Some("Show topic")
            );
        })
        .expect("the eyes came back");
    restarted.run_until_parked();
    let saved = std::fs::read_to_string(root.path().join("state/workspace.json"))
        .expect("the workspace file");
    assert!(saved.contains("refs/heads/topic"), "{saved}");
    assert!(
        !saved.contains("refs/heads/gone"),
        "a hidden ref that no longer exists is dropped when the repository opens: {saved}"
    );
}

/// Hiding Remotes is saved as the group, not as each branch: every remote
/// branch stays hidden after a restart, including one fetched while hidden.
#[gpui_kit::test]
fn hiding_remotes_survives_a_restart_for_every_remote_branch_even_a_later_one(
    cx: &mut TestAppContext,
) {
    let (fixture, own) = eye_fixture();
    let root = state_root();
    let handle = open_with_state(cx, &root);
    open_eye_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-eye/remotes");
    settle_until(cx, handle, |window| {
        eye_label(window, "remotes").as_deref() == Some("Show every remote")
    });
    cx.run_until_parked();
    fixture.cache_remote_ref("later", own);
    fixture
        .repository
        .reference("refs/remotes/upstream/new", own, false, "fetched")
        .expect("another remote's branch");

    let mut restarted = cx.new_app();
    let handle = open_with_state(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        eye_label(window, "remotes").as_deref() == Some("Show every remote")
            && eye_label(window, "refs/remotes/upstream/").is_some()
    });
    restarted
        .update_window(handle, |_, window, _| {
            assert_eq!(
                eye_label(window, "refs/remotes/origin/").as_deref(),
                Some("Show origin"),
                "the branch fetched while hidden starts hidden"
            );
            assert_eq!(
                eye_label(window, "refs/remotes/upstream/").as_deref(),
                Some("Show upstream")
            );
        })
        .expect("every remote branch is still hidden");
    restarted.run_until_parked();
    let saved = std::fs::read_to_string(root.path().join("state/workspace.json"))
        .expect("the workspace file");
    assert!(saved.contains("hidden_prefixes"), "{saved}");
    assert!(!saved.contains("origin/later"), "{saved}");
}

#[gpui_kit::test]
fn eyes_stay_with_their_repository_across_a_switch_and_back(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    let (other, _) = history_fixture();
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| row_count(window) == 3);

    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, other.path())
    })
    .expect("open the other repository");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/topic")
            .is_none()
            && eye_label(window, "refs/heads/main").as_deref() == Some("Hide main")
            && row_count(window) == 3
    });

    open_eye_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| row_count(window) == 3);
    cx.update_window(handle, |_, window, _| {
        assert!(!commit_listed(window, own));
        assert_eq!(
            eye_label(window, "refs/heads/topic").as_deref(),
            Some("Show topic")
        );
    })
    .expect("topic is still hidden in its own repository");
}

#[gpui_kit::test]
fn an_eye_toggled_while_a_reveal_is_paging_keeps_the_reveal_on_the_new_graph(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let root = fixture.commit("Root", &[("log.txt", "0\n")]);
    fixture
        .repository
        .reference("refs/heads/legacy", root, true, "fixture ref")
        .expect("legacy");
    let mut tip = root;
    for index in 1..60 {
        tip = commit_on(
            &fixture,
            "refs/heads/main",
            tip,
            &format!("Commit {index}"),
            1_709_543_520 + index * 60,
        );
    }
    // Only topic reaches this commit, which sorts beside the root.
    let own = commit_on(
        &fixture,
        "refs/heads/topic",
        root,
        "Only on topic",
        1_709_543_530,
    );
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path())
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/legacy")
            .is_some()
            && commit_listed(window, tip)
    });

    // The reveal needs a second page; the eye changes the graph before it lands.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-sidebar-ref/refs/heads/legacy", cx);
        // The eye is drawn while its row has the pointer.
        window.hover("proofread-sidebar-ref/refs/heads/topic", cx);
        window.render_frame(cx);
        window.click("proofread-sidebar-eye/refs/heads/topic", cx);
    })
    .expect("reveal, then hide topic");
    settle_until(cx, handle, |window| commit_selected(window, root));
    cx.update_window(handle, |_, window, _| {
        assert!(support::is_inspecting(window, "refs/heads/legacy"));
        assert!(
            !commit_listed(window, own),
            "the re-read graph is the one shown"
        );
        assert!(window.try_find("proofread-navigation-problem").is_none());
    })
    .expect("the reveal landed on the new graph");
}

#[gpui_kit::test]
fn hiding_the_ref_whose_reveal_is_paging_leaves_nothing_marked(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = fixture.commit("Root", &[("log.txt", "0\n")]);
    fixture
        .repository
        .reference("refs/heads/legacy", root, true, "fixture ref")
        .expect("legacy");
    let mut tip = root;
    for index in 1..60 {
        tip = commit_on(
            &fixture,
            "refs/heads/main",
            tip,
            &format!("Commit {index}"),
            1_709_543_520 + index * 60,
        );
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path())
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-ref/refs/heads/legacy")
            .is_some()
            && commit_listed(window, tip)
    });

    // The reveal needs a second page; its own ref is hidden before it lands.
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("proofread-sidebar-ref/refs/heads/legacy", cx);
        window.click("proofread-sidebar-eye/refs/heads/legacy", cx);
    })
    .expect("reveal legacy, then hide it");
    settle_until(cx, handle, |window| {
        eye_label(window, "refs/heads/legacy").as_deref() == Some("Show legacy")
    });
    for _ in 0..20 {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("settle");
    }
    cx.update_window(handle, |_, window, _| {
        assert!(
            !support::is_inspecting(window, "refs/heads/legacy"),
            "a reveal that was given up marks nothing"
        );
        assert!(!commit_selected(window, root));
    })
    .expect("nothing marked");
}

/// `main` with three commits, `topic`, and two branches under `claude/`, each
/// with a commit of its own, and a tag on the root.
fn folder_fixture() -> (Fixture, git2::Oid, git2::Oid) {
    let (fixture, [root, second, _]) = history_fixture();
    let one = commit_on(
        &fixture,
        "refs/heads/claude/one",
        second,
        "Only on claude one",
        1_709_543_400,
    );
    let two = commit_on(
        &fixture,
        "refs/heads/claude/two",
        second,
        "Only on claude two",
        1_709_543_500,
    );
    fixture
        .repository
        .branch(
            "topic",
            &fixture.repository.find_commit(root).expect("the root"),
            false,
        )
        .expect("a plain branch");
    fixture
        .repository
        .reference("refs/tags/v1", root, false, "a tag")
        .expect("a tag");
    (fixture, one, two)
}

fn open_folder_fixture(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
    cx.update_window(handle, |_, window, cx| open_repository(window, cx, path))
        .expect("open the repository dialog");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-sidebar-folder/refs/heads/claude/")
            .is_some()
            && row_count(window) > 0
    });
}

#[gpui_kit::test]
fn tags_are_a_section_with_a_count_an_eye_and_rows_that_reveal(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let root = ref_oid(&fixture, "refs/tags/v1");
    let handle = open_proofread(cx);
    open_folder_fixture(cx, handle, fixture.path());
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-sidebar-section/tags").label(),
            Some("Tags · 1")
        );
        assert_eq!(
            window.find("proofread-sidebar-section/tags").expanded(),
            Some(false),
            "tags start closed"
        );
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/tags/v1")
                .is_none()
        );
        window.click("proofread-sidebar-section/tags", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-sidebar-ref/refs/tags/v1").label(),
            Some("v1")
        );
        assert_eq!(eye_label(window, "tags").as_deref(), Some("Hide every tag"));
        assert_eq!(
            window.find("proofread-sidebar-section/branches").label(),
            Some("Branches · 4")
        );
    })
    .expect("the sections");
    click(cx, handle, "proofread-sidebar-ref/refs/tags/v1");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/tags/v1") && commit_selected(window, root)
    });
}

#[gpui_kit::test]
fn tags_is_a_heading_of_the_same_role_and_level_as_branches(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let handle = open_proofread(cx);
    open_folder_fixture(cx, handle, fixture.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let branches = window.find("proofread-sidebar-section/branches");
        let tags = window.find("proofread-sidebar-section/tags");
        assert_eq!(branches.role(), Some(gpui_kit::Role::Heading));
        assert_eq!(
            tags.role(),
            branches.role(),
            "Tags is a heading like Branches, not a row that reads as a remote"
        );
        assert_eq!(
            tags.bounds().left(),
            branches.bounds().left(),
            "Tags is at the level of Branches, not under a remote"
        );
        assert_eq!(tags.bounds().size.width, branches.bounds().size.width);
        assert_eq!(tags.label(), Some("Tags \u{b7} 1"));
    })
    .expect("the headings");
}

#[gpui_kit::test]
fn an_opened_tags_section_stays_open_after_a_restart(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let root = state_root();
    let handle = open_with_state(cx, &root);
    open_folder_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-section/tags");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/tags/v1")
                .is_some()
        );
    })
    .expect("the tags are open");
    cx.run_until_parked();

    let mut restarted = cx.new_app();
    let handle = open_with_state(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window.try_find("proofread-sidebar-section/tags").is_some()
    });
    restarted
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("proofread-sidebar-section/tags").expanded(),
                Some(true)
            );
            assert!(
                window
                    .try_find("proofread-sidebar-ref/refs/tags/v1")
                    .is_some()
            );
        })
        .expect("the tags came back open");
}

/// While a tag is inspected its section is held open, so Left on its row
/// cannot close it; it must not forget that the reviewer opened it either.
#[gpui_kit::test]
fn left_on_an_inspected_tag_keeps_the_tags_section_as_it_was(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let root = ref_oid(&fixture, "refs/tags/v1");
    let handle = open_proofread(cx);
    open_folder_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-section/tags");
    click(cx, handle, "proofread-sidebar-ref/refs/tags/v1");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/tags/v1") && commit_selected(window, root)
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Tab through the panes to the sidebar; its cursor is on the tag.
        for _ in 0..6 {
            if window.find("proofread-sidebar").focused() == Some(true) {
                break;
            }
            window.press("shift-tab", cx);
            window.render_frame(cx);
        }
        assert_eq!(window.find("proofread-sidebar").focused(), Some(true));
        window.press("left", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-sidebar-section/tags").expanded(),
            Some(true),
            "the inspected tag's section stays open"
        );
    })
    .expect("Left on the inspected tag");
    // Another ref is revealed: the section is as the reviewer left it, open.
    click(cx, handle, "proofread-sidebar-ref/refs/heads/claude/one");
    settle_until(cx, handle, |window| {
        support::is_inspecting(window, "refs/heads/claude/one")
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-sidebar-section/tags").expanded(),
            Some(true),
            "the reviewer opened Tags and did not close it"
        );
    })
    .expect("the tags are still open");
}

#[gpui_kit::test]
fn slash_prefixed_branches_fold_into_folders_that_open_and_close(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let handle = open_proofread(cx);
    open_folder_fixture(cx, handle, fixture.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let folder = window.find("proofread-sidebar-folder/refs/heads/claude/");
        assert_eq!(folder.label(), Some("claude/ · 2"));
        assert_eq!(folder.expanded(), Some(true), "folders start open");
        assert_eq!(
            window
                .find("proofread-sidebar-ref/refs/heads/claude/one")
                .label(),
            Some("one"),
            "a branch in a folder is named without it"
        );
        window.click("proofread-sidebar-folder/refs/heads/claude/", cx);
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/heads/claude/one")
                .is_none(),
            "closing the folder hides its branches"
        );
        assert_eq!(
            window
                .find("proofread-sidebar-folder/refs/heads/claude/")
                .expanded(),
            Some(false)
        );
    })
    .expect("fold and unfold");
}

#[gpui_kit::test]
fn a_folders_eye_hides_the_commits_only_its_branches_reach(cx: &mut TestAppContext) {
    let (fixture, one, two) = folder_fixture();
    let handle = open_proofread(cx);
    open_folder_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| {
        commit_listed(window, one) && commit_listed(window, two)
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            eye_label(window, "refs/heads/claude/").as_deref(),
            Some("Hide claude/")
        );
    })
    .expect("the folder's eye");
    click(cx, handle, "proofread-sidebar-eye/refs/heads/claude/");
    settle_until(cx, handle, |window| {
        !commit_listed(window, one) && !commit_listed(window, two)
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            eye_label(window, "refs/heads/claude/").as_deref(),
            Some("Show claude/")
        );
        assert_eq!(
            eye_label(window, "refs/heads/claude/one").as_deref(),
            Some("Show claude/one"),
            "each branch's own eye follows"
        );
    })
    .expect("the folder is hidden");
}

#[gpui_kit::test]
fn left_and_right_close_and_open_a_folder_as_they_do_a_remote(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let handle = open_proofread(cx);
    open_folder_fixture(cx, handle, fixture.path());
    let child = "proofread-sidebar-ref/refs/heads/claude/one";
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("shift-tab", cx);
        window.render_frame(cx);
        // main, topic, then the claude/ folder.
        window.press("down", cx);
        window.press("down", cx);
        window.press("left", cx);
        window.render_frame(cx);
        assert!(window.try_find(child).is_none(), "Left closes the folder");
        window.press("right", cx);
        window.render_frame(cx);
        assert!(window.try_find(child).is_some(), "Right opens it");
        // On a branch in the folder, Left closes the folder and lands on it.
        window.press("down", cx);
        window.press("left", cx);
        window.render_frame(cx);
        assert!(window.try_find(child).is_none());
        window.press("right", cx);
        window.render_frame(cx);
        assert!(
            window.try_find(child).is_some(),
            "the cursor went back to the folder, so Right opens it again"
        );
    })
    .expect("fold a folder by keyboard");
}

#[gpui_kit::test]
fn a_closed_folder_stays_closed_after_a_restart(cx: &mut TestAppContext) {
    let (fixture, _, _) = folder_fixture();
    let root = state_root();
    let handle = open_with_state(cx, &root);
    open_folder_fixture(cx, handle, fixture.path());
    click(cx, handle, "proofread-sidebar-folder/refs/heads/claude/");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("proofread-sidebar-ref/refs/heads/claude/one")
                .is_none()
        );
    })
    .expect("the folder is closed");
    cx.run_until_parked();

    let mut restarted = cx.new_app();
    let handle = open_with_state(&mut restarted, &root);
    settle_until(&mut restarted, handle, |window| {
        window
            .try_find("proofread-sidebar-folder/refs/heads/claude/")
            .is_some()
    });
    restarted
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window
                    .find("proofread-sidebar-folder/refs/heads/claude/")
                    .expanded(),
                Some(false)
            );
            assert!(
                window
                    .try_find("proofread-sidebar-ref/refs/heads/claude/one")
                    .is_none()
            );
        })
        .expect("the folder came back closed");
    restarted.run_until_parked();
    let saved = std::fs::read_to_string(root.path().join("state/workspace.json"))
        .expect("the workspace file");
    assert!(saved.contains("closed_folders"), "{saved}");
    assert!(saved.contains("refs/heads/claude/"), "{saved}");
}

#[gpui_kit::test]
fn a_commit_hidden_from_the_graph_says_so_and_show_brings_it_back(cx: &mut TestAppContext) {
    let (fixture, own) = eye_fixture();
    let handle = open_proofread(cx);
    open_eye_fixture(cx, handle, fixture.path());
    settle_until(cx, handle, |window| row_count(window) == 4);
    let row =
        history_identity::commit_row(&proofread_review::ComparisonId::new(format!("git/{own}")));
    cx.update_window(handle, |_, window, cx| window.click(row.clone(), cx))
        .expect("select the commit only topic reaches");
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-commit-subject")
            .and_then(|s| s.label().map(str::to_owned))
            == Some("Only on topic".to_owned())
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find("proofread-commit-hidden").is_none(),
            "a commit in the graph says nothing about being hidden"
        );
    })
    .expect("a visible commit");

    click(cx, handle, "proofread-sidebar-eye/refs/heads/topic");
    settle_until(cx, handle, |window| {
        row_count(window) == 3 && window.try_find("proofread-commit-hidden").is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-commit-hidden").label(),
            Some("Hidden from the graph")
        );
        assert_eq!(window.find("proofread-commit-show").label(), Some("Show"));
    })
    .expect("the hidden note");

    click(cx, handle, "proofread-commit-show");
    settle_until(cx, handle, |window| {
        row_count(window) == 4
            && commit_listed(window, own)
            && window.try_find("proofread-commit-hidden").is_none()
    });
}

// ---------------------------------------------------------------------------
// The palette's Review commands, their keys and their order
// ---------------------------------------------------------------------------

/// Select the first commit row of the history, so the commit's own commands can run.
fn select_first_commit(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        let row = window
            .find_all_by_role(Role::ListItem)
            .iter()
            .find_map(|row| match row.path().last() {
                Some(gpui_kit::ElementId::Name(id)) if id.starts_with("proofread-commit-row/") => {
                    Some(id.to_string())
                }
                _ => None,
            })
            .expect("a commit row");
        window.click(row, cx);
        window.render_frame(cx);
    })
    .expect("select a commit");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-commit-subject").is_some()
    });
}

#[gpui_kit::test]
fn the_palette_shows_enter_for_reviewing_the_selected_commit(cx: &mut TestAppContext) {
    let (fixture, _keep, _linked) = sidebar_fixture();
    let handle = open_sidebar_fixture(cx, &fixture);
    select_first_commit(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        let label =
            support::command_label(window, cx, "review the selected", "review-selected-commit")
                .expect("the palette lists the command");
        assert!(label.ends_with("· Enter"), "{label}");
    })
    .expect("the palette row's key");
}

#[gpui_kit::test]
fn the_palette_has_a_command_for_each_review_preset_and_says_why_one_cannot_run(
    cx: &mut TestAppContext,
) {
    let handle = open_proofread(cx);
    for (id, query) in [
        ("review-new-since", "Review: new since"),
        ("review-whole-branch", "Review: whole branch"),
        ("review-this-commit-only", "Review: this commit only"),
        ("review-selected-commits", "Review: the selected commits"),
    ] {
        cx.update_window(handle, |_, window, cx| {
            let label = support::command_label(window, cx, query, id)
                .unwrap_or_else(|| panic!("the palette lists {id}"));
            assert!(label.starts_with(query), "{label}");
            assert!(label.contains("Unavailable: "), "{id}: {label}");
        })
        .expect("a preset command without a repository");
    }
}

#[gpui_kit::test]
fn the_palette_ranks_the_commands_that_can_run_above_those_that_cannot(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        support::run_command(window, cx, "open sample review");
        window.render_frame(cx);
    })
    .expect("open the sample");
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-k", cx);
        window.render_frame(cx);
        window.input("review", cx);
        window.render_frame(cx);
        let rows: Vec<(bool, f32)> = window
            .elements()
            .iter()
            .filter_map(|element| {
                let Some(gpui_kit::ElementId::Name(id)) = element.path().last() else {
                    return None;
                };
                id.starts_with("proofread-command/").then(|| {
                    let unavailable = element.label().is_some_and(|l| l.contains("Unavailable: "));
                    (unavailable, f32::from(element.bounds().origin.y))
                })
            })
            .collect();
        assert!(rows.iter().any(|(unavailable, _)| *unavailable), "{rows:?}");
        assert!(rows.iter().any(|(unavailable, _)| !unavailable), "{rows:?}");
        let last_available = rows
            .iter()
            .filter(|(unavailable, _)| !unavailable)
            .map(|(_, y)| *y)
            .fold(f32::MIN, f32::max);
        let first_unavailable = rows
            .iter()
            .filter(|(unavailable, _)| *unavailable)
            .map(|(_, y)| *y)
            .fold(f32::MAX, f32::min);
        assert!(last_available < first_unavailable, "{rows:?}");
    })
    .expect("list the palette");
}
