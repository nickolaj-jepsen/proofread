//! UI integration tests: follow one file across the open repository's commits.
//!
//! Every test drives the production Proofread window — its breadcrumb, the
//! commit rows it read, the detail region, the file-scope command, and the
//! scope's own rows — through the pointer and keyboard surfaces a reviewer has.
//! Repositories are temporary and created per test with libgit2, including a
//! real rename, commits that do not touch the followed file, and one commit
//! that changes several files so that "return to the original review position"
//! has a file and a change to return to.
//!
//! Two facts are deliberately observed rather than inferred: the rows of a
//! file's history are the repository's own matches (an unrelated commit is
//! absent, a rename states both of its names), and leaving the scope restores
//! the comparison *and* the file and change the reviewer was reading.
//!
//! A file's history can also be an empty answer. No comparison can produce that
//! answer from a file it shows — the commit that changed the file is itself a
//! match — so the empty case is proven at the adapter boundary below, which is
//! the answer the scope renders as "No commit in this history touched …".

use crate::support;

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px};
use tempfile::TempDir;

/// A temporary real repository, created with libgit2.
struct Fixture {
    dir: TempDir,
    repository: git2::Repository,
    /// Commits advance one minute apart, so history order is deterministic.
    ticks: i64,
}

impl Fixture {
    fn empty() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        Self {
            dir,
            repository,
            ticks: 0,
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Point `main` at a new root commit that never had the fixture's files.
    ///
    /// The commits a rendered comparison described are then reachable from no
    /// tip: reading the file's history again asks today's refs, not the ones the
    /// comparison was read under.
    fn branch_to_unrelated_root(&self) -> git2::Oid {
        let mut builder = self.repository.treebuilder(None).expect("a tree builder");
        let blob = self
            .repository
            .blob(b"unrelated\n")
            .expect("an unrelated blob");
        builder
            .insert("unrelated.txt", blob, 0o100_644)
            .expect("an unrelated entry");
        let tree_id = builder.write().expect("an unrelated tree");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        let signature = git2::Signature::new(
            "Mallory",
            "mallory@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let root = self
            .repository
            .commit(None, &signature, &signature, "Start over", &tree, &[])
            .expect("an unrelated root commit");
        self.repository
            .reference("refs/heads/main", root, true, "move the branch")
            .expect("the branch moves");
        root
    }

    /// Commit the working directory as it stands now.
    ///
    /// Files removed from the directory are removed from the index too, so a
    /// rename is a real deletion plus a real creation of identical content —
    /// which is what the adapter's bounded rename detection recognises.
    fn commit(&mut self, message: &str) -> git2::Oid {
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        let staged: Vec<PathBuf> = index
            .iter()
            .map(|entry| {
                self.path()
                    .join(String::from_utf8_lossy(&entry.path).as_ref())
            })
            .filter(|path| !path.exists())
            .collect();
        for path in &staged {
            let relative = path.strip_prefix(self.path()).expect("a repository path");
            index
                .remove_path(relative)
                .expect("drop a removed fixture file");
        }
        let tree_id = index.write_tree().expect("a fixture tree");
        index.write().expect("write the fixture index");
        let tree = self.repository.find_tree(tree_id).expect("a tree");
        self.ticks += 60;
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520 + self.ticks, 60),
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
}

/// Write one file into the working directory of `fixture`.
fn write(fixture: &Fixture, path: &str, content: &str) {
    let full = fixture.path().join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).expect("a fixture directory");
    }
    std::fs::write(full, content).expect("a fixture file");
}

/// Remove one file from the working directory of `fixture`.
fn remove(fixture: &Fixture, path: &str) {
    std::fs::remove_file(fixture.path().join(path)).expect("a removed fixture file");
}

/// The followed file, before and after its rename, with unrelated changes
/// between them and a head commit that changes three files.
struct History {
    added: git2::Oid,
    renamed: git2::Oid,
    unrelated: git2::Oid,
    head: git2::Oid,
}

/// A repository whose one file exercises every fact the scope has to state.
fn history_fixture() -> (Fixture, History) {
    let mut fixture = Fixture::empty();
    let view = numbered_source("pub const WIDTH: f32 = 15.0;");
    write(
        &fixture,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/proofread\"]\n",
    );
    write(&fixture, "notes.txt", "alpha\n");
    // Listed before the followed file, so the file the reviewer lands on in this
    // commit is not the first.
    write(&fixture, "docs/guide.md", "guide\n");
    write(&fixture, "src/old.rs", &view);
    let added = fixture.commit("Add the workspace");

    // The same bytes under a new name: an object-identical rename, which the
    // adapter's bounded detection recognises at any size.
    remove(&fixture, "src/old.rs");
    write(&fixture, "src/view.rs", &view);
    let renamed = fixture.commit("Name the view module");

    // A commit that leaves the followed file alone. It must never appear in the
    // scope: a file's history is the commits that changed *that file*.
    write(
        &fixture,
        "src/detail.rs",
        "pub fn render() -> &'static str {\n    \"diff\"\n}\n",
    );
    let unrelated = fixture.commit("Add the diff region");

    // Three changed files, so the detail region can be moved off its first file
    // and a return has a position to restore. The followed file changes twice,
    // far apart, so it has two changed groups of its own.
    let tuned = view
        .replacen("WIDTH: f32 = 15.0", "WIDTH: f32 = 18.0", 1)
        .replacen("pub fn tail() {}", "pub fn tail() {\n    scroll();\n}", 1);
    write(&fixture, "src/view.rs", &tuned);
    write(
        &fixture,
        "src/detail.rs",
        "pub fn render() -> &'static str {\n    \"side by side\"\n}\n",
    );
    write(&fixture, "notes.txt", "alpha\nbeta\n");
    let head = fixture.commit("Tune the view");
    (
        fixture,
        History {
            added,
            renamed,
            unrelated,
            head,
        },
    )
}

/// A thirty-line source file whose first and last lines can change separately.
fn numbered_source(first: &str) -> String {
    let mut source = String::from(first);
    source.push('\n');
    for line in 2..30 {
        source.push_str(&format!("pub fn step_{line}() {{}}\n"));
    }
    source.push_str("pub fn tail() {}\n");
    source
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
                "proofread-list-column-header",
                "proofread-follow-band",
                "proofread-follow-path",
                "proofread-follow-summary",
                "proofread-follow-bound",
                "proofread-follow-problem",
                "proofread-follow-notice",
                "proofread-commit-subject",
                "proofread-file-indicator",
                "proofread-change-indicator",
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
            format!("markers={markers:?} rows={:?}", row_labels(window))
        })
        .unwrap_or_else(|error| format!("window gone: {error}"));
    panic!("the workspace did not reach the expected state within 30 s: {diagnostics}");
}

fn row_labels(window: &gpui_kit::Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .map(|row| row.label().unwrap_or_default().to_owned())
        .collect()
}

fn row_count(window: &gpui_kit::Window) -> usize {
    window.find_all_by_role(Role::ListItem).len()
}

/// Start the app on `fixture` and wait until its history has been read.
fn opened_at(cx: &mut TestAppContext, fixture: &Fixture, rows: usize) -> AnyWindowHandle {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    settle_until(cx, handle, |window| row_count(window) == rows);
    handle
}

/// The labels of the scope's band, as a reviewer reads them.
struct Band {
    path: Option<String>,
    summary: Option<String>,
    bound: Option<String>,
}

fn band(window: &gpui_kit::Window) -> Band {
    let read = |id: &'static str| {
        window
            .try_find(id)
            .and_then(|element| element.label().map(str::to_owned))
    };
    Band {
        path: read("proofread-follow-path"),
        summary: read("proofread-follow-summary"),
        bound: read("proofread-follow-bound"),
    }
}

/// Which row the history list shows as selected.
fn selected_row(window: &gpui_kit::Window) -> Option<String> {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .find(|row| row.selected() == Some(true))
        .and_then(|row| row.label().map(str::to_owned))
}

#[gpui_kit::test]
fn following_the_displayed_file_lists_only_its_commits_and_names_its_rename(
    cx: &mut TestAppContext,
) {
    let (fixture, history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);

    // The head commit changes three files; the followed one is the second
    // in the file tree's order.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3"),
            "the detail region is showing the followed file"
        );
        assert_eq!(
            window.find("proofread-follow-file").label(),
            Some("Follow this file"),
            "the file scope is offered beside the comparison it acts on"
        );
        // Pointer: the command where the file is shown.
        window.click("proofread-follow-file", cx);
    })
    .expect("follow the displayed file");
    settle_until(cx, handle, |window| {
        band(window).summary.as_deref() == Some("3 commits changed this file · newest first")
    });

    cx.update_window(handle, |_, window, _| {
        let band = band(window);
        assert_eq!(band.path.as_deref(), Some("src/view.rs"));
        assert_eq!(
            window.find("proofread-list-column-header").label(),
            Some("File history"),
            "the history pane names its narrowed scope"
        );
        assert!(
            band.bound.is_none(),
            "three commits are the whole answer, so no bound is claimed"
        );
        // The followed file's own commits, newest first, and nothing else: the
        // commit that only touched src/detail.rs is not part of this history.
        let rows = row_labels(window);
        assert_eq!(
            rows.len(),
            3,
            "one row per commit that changed the file: {rows:?}"
        );
        assert!(
            rows[0].starts_with(&short(&history.head)) && rows[0].contains("Tune the view"),
            "the newest change to the file leads the list: {rows:?}"
        );
        assert!(
            rows[1].starts_with(&short(&history.renamed))
                && rows[1].contains("Name the view module")
                && rows[1].contains("src/old.rs → src/view.rs"),
            "the rename row states both of the file's names: {rows:?}"
        );
        assert!(
            rows[2].contains("Add the workspace")
                && rows[2].contains("added")
                && rows[2].contains("src/old.rs"),
            "a commit older than the rename names the file as it was then: {rows:?}"
        );
        assert!(
            !rows.iter().any(|row| row.contains("Add the diff region")),
            "a commit that did not change the file is not in its history: {rows:?}"
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.contains(&short(&history.unrelated))),
            "the unrelated commit's identity appears nowhere"
        );
        assert_eq!(
            window.find("proofread-follow-file").label(),
            Some("Return to review"),
            "the command states the scope is open beside the comparison"
        );
    })
    .expect("the file's history");
}

#[gpui_kit::test]
fn keyboard_navigation_reads_another_commit_and_returns_to_the_review_position(
    cx: &mut TestAppContext,
) {
    let (fixture, history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);

    // Read position: the second file of the head commit, at its second change.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        window.press("n", cx);
    })
    .expect("move inside the comparison");
    let (file_before, change_before) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (
                window
                    .find("proofread-file-indicator")
                    .label()
                    .map(str::to_owned),
                window
                    .find("proofread-change-indicator")
                    .label()
                    .map(str::to_owned),
            )
        })
        .expect("the reading position");
    assert_eq!(file_before.as_deref(), Some("File 2 of 3"));
    assert_eq!(
        change_before.as_deref(),
        Some("Change 2 of 2"),
        "the followed file has two changed groups to return to"
    );

    // Keyboard: the workspace command, from where the reviewer is reading.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-f", cx);
    })
    .expect("follow from the keyboard");
    settle_until(cx, handle, |window| {
        band(window).summary.as_deref() == Some("3 commits changed this file · newest first")
    });

    // The scope's rows are the pane's list, and the command handed the keyboard
    // to that pane: its own keys step them without another click. Down twice
    // selects the oldest change to the file, the commit that added it under its
    // first name.
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "following hands the keyboard to the list it opened"
        );
        window.press("down", cx);
        window.press("down", cx);
    })
    .expect("step through the file's history");
    settle_until(cx, handle, |window| {
        window
            .find("proofread-commit-subject")
            .label()
            .is_some_and(|subject| subject == "Add the workspace")
    });

    cx.update_window(handle, |_, window, _| {
        let rows = row_labels(window);
        assert!(
            selected_row(window).is_some_and(|row| row.contains(&short(&history.added))),
            "the oldest row is selected: {rows:?}"
        );
        // The row is a destination inside this commit's comparison: the file it
        // names is selected there, not the first file of that comparison.
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 4"),
            "the followed file is what the reviewer lands on in the older commit"
        );
        assert!(
            window.try_find("proofread-follow-notice").is_none(),
            "the followed file is part of that commit's comparison"
        );
    })
    .expect("the older commit's comparison");

    // Return, by the scope's own control, to the comparison and position left.
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-return-to-review", cx);
    })
    .expect("return to the review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-follow-band").is_none()
            && window.find("proofread-commit-subject").label().is_some()
    });

    for _ in 0..4 {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("settle the landing");
    }
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Tune the view"),
            "the comparison the reviewer left is shown again"
        );
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            file_before.as_deref(),
            "the file the reviewer was reading is restored"
        );
        assert_eq!(
            window.find("proofread-change-indicator").label(),
            change_before.as_deref(),
            "the change inside that file is restored, not reset to the first"
        );
        // The commit is one scroll: the place includes where the scroll is,
        // so the change the reviewer was on is at the top again, not merely
        // counted as the current one.
        let body = window.find("diff-body").bounds();
        let line = support::find_all_by_name(window, "    scroll();")
            .iter()
            .find(|line| line.visible())
            .map(|line| line.bounds().top());
        assert!(
            line.is_some_and(|top| (top - body.top()).abs() < gpui_kit::px(60.)),
            "the change the reviewer left is at the top of the scroll: {line:?} in {body:?}"
        );
        assert_eq!(
            window.find("proofread-list-column-header").label(),
            Some("Commits"),
            "the pane is the repository's history again"
        );
        assert_eq!(
            window.find("proofread-follow-file").label(),
            Some("Follow this file"),
            "the command offers the scope again"
        );
        assert_eq!(
            row_count(window),
            4,
            "the repository's own commits are listed again"
        );
    })
    .expect("the restored review");
}

#[gpui_kit::test]
fn the_review_menu_keys_leave_a_followed_files_list_with_the_keyboard(cx: &mut TestAppContext) {
    let (fixture, _history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
    })
    .expect("go to the second file");
    cx.update_window(handle, |_, window, cx| window.press("ctrl-shift-f", cx))
        .expect("follow the displayed file");
    settle_until(cx, handle, |window| {
        band(window).summary.as_deref() == Some("3 commits changed this file · newest first")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-list-column").focused(),
            Some(true),
            "following hands the keyboard to the list it opened"
        );
    })
    .expect("the list has the keyboard");
    // The file's rows have no menu of their own: the keys open nothing and
    // the keyboard stays with the list.
    for key in ["enter", "shift-f10", "menu"] {
        cx.update_window(handle, |_, window, cx| {
            window.press(key, cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("proofread-list-column").focused(),
                Some(true),
                "{key} leaves the keyboard with the list"
            );
        })
        .expect("press the key");
    }
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        window.press("down", cx);
    })
    .expect("step through the file's history");
    settle_until(cx, handle, |window| {
        window
            .find("proofread-commit-subject")
            .label()
            .is_some_and(|subject| subject == "Add the workspace")
    });
}

#[gpui_kit::test]
fn the_keyboard_returns_to_the_review_as_well(cx: &mut TestAppContext) {
    let (fixture, _history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        window.press("ctrl-shift-f", cx);
    })
    .expect("follow the displayed file");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-follow-band").is_some()
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            window.try_find("proofread-detail-error").is_none()
                && window.try_find("proofread-comparison-loading").is_none(),
            "following a file does not disturb the comparison being read"
        );
        window.press("ctrl-shift-r", cx);
    })
    .expect("return from the keyboard");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-follow-band").is_none()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3"),
            "the keyboard return restores the file too"
        );
    })
    .expect("the restored review");
}

#[gpui_kit::test]
fn a_file_with_more_history_than_the_bound_states_the_limit_and_shows_the_newest(
    cx: &mut TestAppContext,
) {
    let mut fixture = Fixture::empty();
    write(
        &fixture,
        "src/view.rs",
        &numbered_source("pub const WIDTH: f32 = 0.0;"),
    );
    fixture.commit("Add the view");
    // One more change to the file than the adapter's page holds: 100 are shown,
    // and the scope must say that the answer is bounded rather than pretend the
    // list is the whole history.
    for step in 1..=proofread_git::FILE_HISTORY_LIMIT {
        write(
            &fixture,
            "src/view.rs",
            &numbered_source(&format!("pub const WIDTH: f32 = {step}.0;")),
        );
        fixture.commit(&format!("Tune the width ({step})"));
    }
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        open_repository(window, cx, fixture.path());
    })
    .expect("open the repository dialog");
    // The commit list is virtualized, so the head commit's row — the fact that
    // the history was read and selected — is what the wait observes.
    settle_until(cx, handle, |window| {
        window.find("proofread-commit-subject").label() == Some("Tune the width (100)")
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-f", cx);
    })
    .expect("follow the displayed file");
    settle_until(cx, handle, |window| band(window).bound.is_some());

    cx.update_window(handle, |_, window, _| {
        let band = band(window);
        assert_eq!(band.path.as_deref(), Some("src/view.rs"));
        assert_eq!(
            band.summary.as_deref(),
            Some("100 commits changed this file · newest first"),
            "the scope counts what it actually read"
        );
        assert_eq!(
            band.bound.as_deref(),
            Some("Newest 100 commits shown. Older changes are not listed."),
            "the bound is stated, not implied by a truncated list"
        );
        let rows = row_labels(window);
        assert!(
            rows[0].contains("Tune the width (100)"),
            "the newest change to the file is the first row: {rows:?}"
        );
    })
    .expect("the bounded answer");
}

#[gpui_kit::test]
fn the_scope_is_only_offered_for_a_file_of_a_local_repository(cx: &mut TestAppContext) {
    let handle = open_proofread(cx);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Nothing is shown yet, so there is no file to follow and no command
        // pretending otherwise.
        assert!(
            window.try_find("proofread-follow-file").is_none(),
            "no command without a comparison"
        );
        support::run_command(window, cx, "Open sample review");
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-context").label(),
            Some("Sample review")
        );
        // The sample's commits are a review a plugin supplied, not a repository:
        // their files have no Git history to follow, and the command says so by
        // being disabled rather than by failing after a click.
        assert!(
            window.try_find("proofread-follow-file").is_none(),
            "a sample comparison offers no repository file to follow"
        );
        let row = support::command_label(window, cx, "follow the file", "follow-file")
            .expect("the palette lists the command");
        assert!(
            row.contains("Choose a commit of an open repository first."),
            "and the palette says why: {row}"
        );
        // The keyboard command cannot open a scope either.
        window.press("ctrl-shift-f", cx);
        assert!(
            window.try_find("proofread-follow-band").is_none(),
            "the dismissed command starts nothing"
        );
    })
    .expect("the sample source");
}

#[gpui_kit::test]
fn the_scope_stays_usable_at_the_minimum_window_and_zoom(cx: &mut TestAppContext) {
    let (fixture, _history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);

    // The theme's base font is the application's zoom, and the window minimum
    // follows it: the scope has to stay whole in the smallest window an author
    // or reviewer can have on screen.
    cx.update(|cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = gpui_kit::px(20.));
    });
    let minimum = cx.update(|cx| proofread::min_window_size(cx));
    cx.simulate_window_resize(handle, minimum);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        // The command follows the file the pane shows, so reach the followed
        // one first; file navigation itself must still work at this size.
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 2 of 3"),
            "file navigation still reaches the followed file at the minimum window"
        );
        window.press("ctrl-shift-f", cx);
    })
    .expect("follow at the minimum window");
    settle_until(cx, handle, |window| {
        band(window).summary.as_deref() == Some("3 commits changed this file · newest first")
    });

    cx.update_window(handle, |_, window, _| {
        let pane = window.find("proofread-list-column").bounds();
        for id in [
            "proofread-follow-band",
            "proofread-follow-path",
            "proofread-follow-summary",
            "proofread-return-to-review",
        ] {
            let element = window.find(id);
            assert!(
                element.visible(),
                "{id} stays visible at the minimum window"
            );
            let bounds = element.bounds();
            assert!(
                bounds.left() >= pane.left() && bounds.right() <= pane.right() + px(1.),
                "{id} stays inside the history pane: {bounds:?} pane={pane:?}"
            );
        }
        assert_eq!(
            window.find("proofread-follow-path").label(),
            Some("src/view.rs"),
            "the followed file is still named in full at the smallest size"
        );
        assert!(
            row_count(window) > 0,
            "the newest commit is still on screen at the smallest size"
        );
        assert_eq!(
            window.find("proofread-follow-file").label(),
            Some("Return to review"),
            "the detail heading still says the scope is open"
        );
    })
    .expect("the minimum review window");
}

#[gpui_kit::test]
fn a_file_whose_commits_left_the_reachable_history_states_no_matches(cx: &mut TestAppContext) {
    let (fixture, _history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-main-area", cx);
        window.press("]", cx);
        window.press("ctrl-shift-f", cx);
    })
    .expect("follow the displayed file");
    settle_until(cx, handle, |window| {
        band(window).summary.as_deref() == Some("3 commits changed this file · newest first")
    });

    // The branch moves to an unrelated root: the commits this comparison was
    // read under are reachable from no tip any more.
    fixture.branch_to_unrelated_root();
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-return-to-review", cx);
    })
    .expect("return to the review");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-follow-band").is_none()
    });

    // Following the same file asks today's refs. The answer is empty, and the
    // scope says exactly that: no matches, no error, and no look-alike row.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-f", cx);
    })
    .expect("follow the same file again");
    settle_until(cx, handle, |window| {
        band(window)
            .summary
            .as_deref()
            .is_some_and(|summary| summary.starts_with("No commit in this history touched"))
    });

    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            band(window).path.as_deref(),
            Some("src/view.rs"),
            "the scope still names the file the review is showing"
        );
        assert_eq!(
            row_count(window),
            0,
            "no commit of the file is reachable, so no row claims one"
        );
        assert_eq!(
            window.find("proofread-follow-empty").label(),
            Some(
                "src/view.rs may be newer than the commits this repository holds, an \
                 earlier name of it may not have been detected as a rename, or the \
                 commit this review came from may no longer be reachable from a ref."
            ),
            "the empty answer is explained, not left as a blank list"
        );
        assert!(
            window.try_find("proofread-follow-problem").is_none(),
            "an empty history is an answer, not a failure"
        );
        assert_eq!(
            window.find("proofread-follow-file").label(),
            Some("Return to review"),
            "the scope is open and can be left"
        );
    })
    .expect("the empty answer");
}

/// A path no reachable commit ever touched.
///
/// This is the answer the scope renders as "No commit in this history touched
/// …": the adapter reports no matches instead of guessing a similar name. A
/// comparison cannot present such a file — the commit it belongs to changed it,
/// and is therefore a match — so the empty answer is proven here, at the same
/// boundary the window calls.
#[test]
fn a_path_no_commit_touched_has_no_history_and_no_guessed_substitute() {
    let (fixture, _history) = history_fixture();
    let asked = proofread_git::FileHistoryPath::from_display("src/gone.rs")
        .expect("a path the adapter could have printed");
    let page =
        proofread_git::read_file_history(fixture.path(), &asked, proofread_git::FILE_HISTORY_LIMIT)
            .expect("the file's history");
    assert!(
        page.is_empty(),
        "no commit touched src/gone.rs, so the answer is empty"
    );
    assert!(
        !page.truncated(),
        "an empty answer is complete, not a bounded page"
    );

    // The nearest similar name with a real history is not returned in its place.
    let sibling = proofread_git::FileHistoryPath::from_display("src/view.rs")
        .expect("a path the adapter printed");
    let page = proofread_git::read_file_history(
        fixture.path(),
        &sibling,
        proofread_git::FILE_HISTORY_LIMIT,
    )
    .expect("the sibling's history");
    assert_eq!(
        page.entries().len(),
        3,
        "the file that really exists reports its own three commits"
    );
    assert!(
        page.entries().iter().all(|entry| {
            matches!(entry.path().display(), "src/view.rs" | "src/old.rs")
                && entry
                    .previous_path()
                    .is_none_or(|previous| previous.display() == "src/old.rs")
        }),
        "every row is the followed file under one of its own names, never a \
         look-alike: {:?}",
        page.entries()
            .iter()
            .map(|entry| entry.path().display().to_owned())
            .collect::<Vec<_>>()
    );
}

/// The first seven characters of a commit identity, as a row shows it.
fn short(oid: &git2::Oid) -> String {
    oid.to_string().chars().take(7).collect()
}

#[gpui_kit::test]
fn the_control_is_offered_at_the_first_file_of_a_commit_too(cx: &mut TestAppContext) {
    let (fixture, _history) = history_fixture();
    let handle = opened_at(cx, &fixture, 4);
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-file-indicator").label(),
            Some("File 1 of 3"),
            "the commit opens on its first file"
        );
        assert_eq!(
            window
                .try_find("proofread-follow-file")
                .and_then(|e| e.label().map(str::to_owned)),
            Some("Follow this file".to_owned()),
            "the file scope is offered at the first file, as the palette offers it"
        );
    })
    .expect("the first file");
}
