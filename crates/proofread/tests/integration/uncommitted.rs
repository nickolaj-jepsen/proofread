use std::path::Path;

use crate::support;
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

const STAGED: &str = "proofread-uncommitted-side/staged";
const UNSTAGED: &str = "proofread-uncommitted-side/unstaged";
const STATUS: &str = "proofread-uncommitted-status";
const UPDATE: &str = "proofread-uncommitted-update";

struct Fixture {
    dir: tempfile::TempDir,
    repository: git2::Repository,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        let fixture = Self { dir, repository };
        fixture.write("notes.txt", "alpha\n");
        fixture.commit("Open the workspace");
        fixture.write("notes.txt", "alpha\nbeta\n");
        fixture.commit("Add a line");
        fixture
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.path().join(path), text).expect("a fixture file");
    }

    fn stage(&self, path: &str) {
        let mut index = self.repository.index().expect("an index");
        index.add_path(Path::new(path)).expect("stage a file");
        index.write().expect("write the index");
    }

    fn commit(&self, message: &str) -> git2::Oid {
        self.stage("notes.txt");
        let mut index = self.repository.index().expect("an index");
        let tree = index.write_tree().expect("a tree");
        let tree = self.repository.find_tree(tree).expect("the tree");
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
        self.repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parent.iter().collect::<Vec<_>>(),
            )
            .expect("a commit")
    }

    fn change_both(&self) {
        self.write("notes.txt", "alpha\nbeta\nstaged line\n");
        self.stage("notes.txt");
        self.write("notes.txt", "alpha\nbeta\nstaged line\nunstaged line\n");
    }
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&Window) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        let reached = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .expect("render the window");
        if reached {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let rows = cx
        .update_window(handle, |_, window, _| labels(window))
        .expect("the window");
    panic!("not reached within 30 s: {what}; rows: {rows:?}");
}

fn rows(window: &Window) -> Vec<ElementSnapshot> {
    window.find_all_by_role(Role::ListItem)
}

fn labels(window: &Window) -> Vec<String> {
    rows(window)
        .iter()
        .map(|row| row.label().unwrap_or_default().to_owned())
        .collect()
}

fn open(cx: &mut TestAppContext, path: &Path) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(path.to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    handle
}

fn click_row(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
    press_row(cx, handle, label, gpui_kit::MouseButton::Left);
}

fn press_row(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    label: &str,
    button: gpui_kit::MouseButton,
) {
    cx.update_window(handle, |_, window, cx| {
        let center = rows(window)
            .iter()
            .find(|row| row.label().is_some_and(|found| found.contains(label)))
            .unwrap_or_else(|| panic!("{label} is a row: {:?}", labels(window)))
            .bounds()
            .center();
        window.pointer_down(center, button, cx);
        window.pointer_up(center, button, cx);
    })
    .expect("press a row");
}

/// A linked worktree on the first commit with an edit of its own, beside an
/// edit in the main checkout. The directory lives as long as what is returned.
fn side_tree(fixture: &Fixture) -> tempfile::TempDir {
    let root = fixture
        .repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .and_then(|head| head.parent(0))
        .expect("the first commit");
    fixture
        .repository
        .branch("side", &root, false)
        .expect("a branch");
    let reference = fixture
        .repository
        .find_reference("refs/heads/side")
        .expect("the branch");
    let elsewhere = tempfile::tempdir().expect("a temporary directory");
    let linked = elsewhere.path().join("side-tree");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(&reference));
    fixture
        .repository
        .worktree("side-tree", &linked, Some(&options))
        .expect("a linked worktree");
    std::fs::write(linked.join("notes.txt"), "alpha\nin the side tree\n").expect("an edit");
    fixture.write("notes.txt", "alpha\nbeta\nin the main tree\n");
    elsewhere
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    if id == "proofread-uncommitted-review" {
        support::settle_main_button(cx, handle);
    }
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .expect("press a control");
}

fn shows(window: &Window, text: &str) -> bool {
    support::find_all_by_name(window, text)
        .iter()
        .any(|element| element.visible())
}

fn tick(cx: &mut TestAppContext) {
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(6));
}

#[gpui_kit::test]
fn a_dirty_checkout_is_a_row_above_its_commit_and_opens_both_sides(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.change_both();
    let index = std::fs::read(fixture.path().join(".git/index")).expect("the index");
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
    cx.update_window(handle, |_, window, _| {
        let labels = labels(window);
        assert_eq!(labels[0], "Uncommitted changes · 1 staged · 1 unstaged");
        assert!(labels[1].contains("Add a line"), "{labels:?}");
        assert_eq!(
            window.find("proofread-commit-subject").label(),
            Some("Add a line"),
            "opening a repository still shows its newest commit"
        );
    })
    .expect("the history");

    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the staged side", |window| {
        shows(window, "staged line") && window.find(STAGED).selected() == Some(true)
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            !shows(window, "unstaged line"),
            "what is not staged is not in the staged side"
        );
        assert!(window.try_find("proofread-commit-subject").is_none());
        assert!(window.try_find("proofread-write-finding").is_none());
        assert!(shows(window, "End of the uncommitted changes"));
    })
    .expect("the staged side");

    click(cx, handle, UNSTAGED);
    settle_until(cx, handle, "the unstaged side", |window| {
        shows(window, "unstaged line") && window.find(UNSTAGED).selected() == Some(true)
    });
    assert_eq!(
        std::fs::read(fixture.path().join(".git/index")).expect("the index"),
        index,
        "reading writes nothing"
    );
}

#[gpui_kit::test]
fn a_clean_checkout_has_no_row_until_a_file_changes(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the commits", |window| rows(window).len() == 2);
    fixture.write("new.txt", "untracked\n");
    tick(cx);
    settle_until(cx, handle, "the row", |window| {
        labels(window)
            .first()
            .is_some_and(|row| row == "Uncommitted changes · 1 unstaged")
    });
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the untracked file", |window| {
        shows(window, "untracked")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(window.find(UNSTAGED).selected(), Some(true));
        assert!(
            window.find(STAGED).disabled() == Some(true),
            "nothing is staged"
        );
    })
    .expect("the unstaged side");
}

#[gpui_kit::test]
fn what_is_read_stays_until_it_is_updated(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.write("notes.txt", "alpha\nbeta\nfirst edit\n");
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the edit", |window| shows(window, "first edit"));
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find(STATUS).is_none(), "nothing changed yet");
    })
    .expect("an up-to-date header");

    fixture.write("notes.txt", "alpha\nbeta\nsecond, longer edit\n");
    tick(cx);
    settle_until(cx, handle, "the notice", |window| {
        window.try_find(UPDATE).is_some()
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            shows(window, "first edit"),
            "the diff does not move by itself"
        );
    })
    .expect("the diff as it was read");

    click(cx, handle, UPDATE);
    settle_until(cx, handle, "the new edit", |window| {
        shows(window, "second, longer edit") && window.try_find(UPDATE).is_none()
    });

    fixture.commit("Keep the edit");
    tick(cx);
    settle_until(cx, handle, "nothing left", |window| {
        window
            .try_find(STATUS)
            .is_some_and(|status| status.label() == Some("Nothing is uncommitted here any more"))
    });
    cx.update_window(handle, |_, window, _| {
        assert!(
            window.try_find(UPDATE).is_none(),
            "there is nothing to read"
        );
        assert!(shows(window, "second, longer edit"));
        assert!(
            labels(window)
                .iter()
                .all(|row| !row.starts_with("Uncommitted")),
            "{:?}",
            labels(window)
        );
    })
    .expect("the diff that was read");
}

#[gpui_kit::test]
fn another_worktrees_changes_stand_on_its_own_commit(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let _elsewhere = side_tree(&fixture);

    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "both rows", |window| rows(window).len() == 4);
    cx.update_window(handle, |_, window, _| {
        let labels = labels(window);
        assert_eq!(labels[0], "Uncommitted changes · 1 unstaged");
        assert!(labels[1].contains("Add a line"), "{labels:?}");
        assert_eq!(labels[2], "Uncommitted changes in side-tree · 1 unstaged");
        assert!(labels[3].contains("Open the workspace"), "{labels:?}");
    })
    .expect("the history");

    click_row(cx, handle, "Uncommitted changes ·");
    settle_until(cx, handle, "this checkout's", |window| {
        shows(window, "in the main tree")
    });
    cx.update_window(handle, |_, window, cx| {
        support::show_sidebar(window, cx);
        window.render_frame(cx);
        assert_eq!(
            window
                .find("proofread-sidebar-uncommitted/side-tree")
                .label(),
            Some("Uncommitted changes in side-tree · 1 unstaged"),
            "the row is named apart from this checkout's"
        );
        window.click("proofread-sidebar-uncommitted/side-tree", cx);
    })
    .expect("choose the worktree's changes in the sidebar");
    settle_until(cx, handle, "the worktree's", |window| {
        shows(window, "in the side tree") && !shows(window, "in the main tree")
    });
}

#[gpui_kit::test]
fn the_arrow_keys_go_through_the_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.change_both();
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the changes", |window| {
        shows(window, "staged line")
    });
    for (key, subject) in [("down", Some("Add a line")), ("up", None)] {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("press an arrow");
        settle_until(cx, handle, key, |window| {
            window
                .try_find("proofread-commit-subject")
                .and_then(|found| found.label().map(str::to_owned))
                .as_deref()
                == subject
                && shows(window, "End of the commit") == subject.is_some()
        });
    }
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-uncommitted-header").is_some());
    })
    .expect("back at the changes");
}

mod review {
    use super::*;

    const REVIEW: &str = "proofread-uncommitted-review";
    const TITLE: &str = "proofread-branch-title";

    fn label_of(window: &Window, id: &'static str) -> Option<String> {
        window
            .try_find(id)
            .and_then(|found| found.label().map(str::to_owned))
    }

    fn open_with_state(cx: &mut TestAppContext, root: &Path) -> AnyWindowHandle {
        cx.update(proofread::init);
        let sources = proofread::ExtensionSources::at(root.join("plugins"), root.join("data"))
            .with_bundled_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"));
        let store = proofread::StateStore::at(root.join("state/workspace.json"));
        support::open_app(cx, support::Entry::State(sources, Some(store))).0
    }

    fn open_repository(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            support::run_command(window, cx, "switch repository");
            window.render_frame(cx);
            support::click_picker_input(window, cx);
            window.input(path.to_string_lossy().as_ref(), cx);
            window.click("proofread-repository-open", cx);
        })
        .expect("open the repository");
    }

    fn write_finding(cx: &mut TestAppContext, handle: AnyWindowHandle, words: &str) {
        support::write_finding_on(cx, handle, 0);
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input(words, cx);
            window.press("secondary-enter", cx);
        })
        .expect("write a finding");
        settle_until(cx, handle, "the finding", |window| {
            shows(window, "Findings · 1")
        });
    }

    #[gpui_kit::test]
    fn a_review_keeps_its_finding_through_an_edit_a_restart_and_a_commit(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.change_both();
        fixture.write("new.txt", "untracked\n");
        let index = std::fs::read(fixture.path().join(".git/index")).expect("the index");
        let root = tempfile::tempdir().expect("a state directory");
        let handle = open_with_state(cx, root.path());
        open_repository(cx, handle, fixture.path());
        settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
        click_row(cx, handle, "Uncommitted changes");
        settle_until(cx, handle, "the way in", |window| {
            window.try_find(REVIEW).is_some()
        });
        click(cx, handle, REVIEW);
        settle_until(cx, handle, "the review", |window| {
            label_of(window, TITLE).as_deref() == Some("Uncommitted changes")
                && label_of(window, "proofread-file-indicator").as_deref() == Some("File 1 of 2")
        });
        cx.update_window(handle, |_, window, _| {
            assert!(shows(window, "staged line") && shows(window, "unstaged line"));
            assert!(
                window.try_find("proofread-comparison-menu").is_none(),
                "there is one thing to compare with"
            );
        })
        .expect("both sides in one review");
        write_finding(cx, handle, "Why this line?");
        assert_eq!(
            std::fs::read(fixture.path().join(".git/index")).expect("the index"),
            index,
            "a review stages nothing"
        );

        fixture.write(
            "notes.txt",
            "and one more\nalpha\nbeta\nstaged line\nunstaged line\n",
        );
        tick(cx);
        settle_until(cx, handle, "the notice", |window| {
            label_of(window, "proofread-revision-notice")
                .is_some_and(|words| words.contains("The files have changed"))
        });
        cx.update_window(handle, |_, window, cx| {
            assert!(!shows(window, "and one more"));
            support::run_command(window, cx, "update review");
        })
        .expect("update the review");
        settle_until(cx, handle, "the update", |window| {
            shows(window, "and one more")
                && shows(window, "Findings · 1")
                && shows(window, "Written on an earlier version of the files")
        });

        let mut again = cx.new_app();
        let handle = open_with_state(&mut again, root.path());
        settle_until(&mut again, handle, "the review again", |window| {
            label_of(window, TITLE).as_deref() == Some("Uncommitted changes")
                && shows(window, "and one more")
                && shows(window, "Findings · 1")
        });

        support::run_command_via(&mut again, handle, "Agent handoff…");
        let mut text = String::new();
        settle_until(&mut again, handle, "the handoff", |window| {
            text = window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .find(|input| input.label() == Some("Handoff preview"))
                .and_then(|input| input.value().map(str::to_owned))
                .unwrap_or_default();
            text.contains("Why this line?")
        });
        let head = fixture
            .repository
            .head()
            .ok()
            .and_then(|head| head.target())
            .expect("HEAD");
        assert!(text.contains("files on disk"), "{text}");
        assert!(text.contains(&format!("git diff {head}\n")), "{text}");
        let ids: Vec<_> = text
            .split(|c: char| !c.is_ascii_hexdigit())
            .filter(|word| word.len() == 40 && *word != head.to_string())
            .collect();
        assert!(ids.is_empty(), "{ids:?} in {text}");
        support::run_command_via(&mut again, handle, "Close");

        fixture.stage("new.txt");
        fixture.commit("Keep all of it");
        tick(&mut again);
        settle_until(&mut again, handle, "nothing left", |window| {
            label_of(window, "proofread-revision-notice")
                .is_some_and(|words| words.contains("Nothing is uncommitted"))
        });
        again
            .update_window(handle, |_, window, _| {
                assert!(shows(window, "Findings · 1"));
            })
            .expect("the review as it was");
    }

    const MENU_ITEM: &str = "proofread-review-preset/uncommitted";

    fn menu_item(window: &Window) -> Option<String> {
        label_of(window, MENU_ITEM)
    }

    #[gpui_kit::test]
    fn a_right_click_on_the_row_reviews_its_changes_without_selecting_it(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.change_both();
        let root = tempfile::tempdir().expect("a state directory");
        let handle = open_with_state(cx, root.path());
        open_repository(cx, handle, fixture.path());
        settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
        click_row(cx, handle, "Add a line");
        settle_until(cx, handle, "the commit", |window| {
            shows(window, "End of the commit")
        });
        press_row(
            cx,
            handle,
            "Uncommitted changes",
            gpui_kit::MouseButton::Right,
        );
        settle_until(cx, handle, "the row's menu", |window| {
            menu_item(window).is_some()
        });
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(menu_item(window).as_deref(), Some("Review changes"));
            assert!(
                window.try_find("proofread-uncommitted-header").is_none(),
                "the commit stays the one being read"
            );
            let row = rows(window)
                .into_iter()
                .find(|row| {
                    row.label()
                        .is_some_and(|label| label.starts_with("Uncommitted"))
                })
                .expect("the row");
            assert_eq!(
                row.selected(),
                Some(true),
                "the row the menu is of is marked"
            );
            window.click(MENU_ITEM, cx);
        })
        .expect("choose Review changes");
        settle_until(cx, handle, "the review", |window| {
            label_of(window, TITLE).as_deref() == Some("Uncommitted changes")
                && shows(window, "staged line")
                && shows(window, "unstaged line")
        });
    }

    #[gpui_kit::test]
    fn the_menu_key_opens_the_selected_rows_menu(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.change_both();
        let root = tempfile::tempdir().expect("a state directory");
        let handle = open_with_state(cx, root.path());
        open_repository(cx, handle, fixture.path());
        settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
        click_row(cx, handle, "Uncommitted changes");
        settle_until(cx, handle, "the changes", |window| {
            window.try_find(REVIEW).is_some()
        });
        for key in ["shift-f10", "menu"] {
            cx.update_window(handle, |_, window, cx| window.press(key, cx))
                .expect("press the menu key");
            settle_until(cx, handle, key, |window| menu_item(window).is_some());
            cx.update_window(handle, |_, window, cx| window.press("escape", cx))
                .expect("close the menu");
            settle_until(cx, handle, "Esc closes the menu", |window| {
                menu_item(window).is_none()
            });
        }
        cx.update_window(handle, |_, window, cx| window.press("shift-f10", cx))
            .expect("open the menu again");
        settle_until(cx, handle, "the menu", |window| menu_item(window).is_some());
        cx.update_window(handle, |_, window, cx| window.press("enter", cx))
            .expect("choose what is highlighted");
        settle_until(cx, handle, "the review", |window| {
            label_of(window, TITLE).as_deref() == Some("Uncommitted changes")
        });
    }

    #[gpui_kit::test]
    fn a_right_click_in_the_sidebar_reviews_that_worktrees_changes(cx: &mut TestAppContext) {
        const SIDE_ROW: &str = "proofread-sidebar-uncommitted/side-tree";
        let fixture = Fixture::new();
        let _elsewhere = side_tree(&fixture);
        let root = tempfile::tempdir().expect("a state directory");
        let handle = open_with_state(cx, root.path());
        open_repository(cx, handle, fixture.path());
        settle_until(cx, handle, "both rows", |window| rows(window).len() == 4);
        cx.update_window(handle, |_, window, cx| {
            support::show_sidebar(window, cx);
            window.render_frame(cx);
            window.right_click(SIDE_ROW, cx);
        })
        .expect("ask for the worktree row's menu");
        settle_until(cx, handle, "the row's menu", |window| {
            menu_item(window).is_some()
        });
        click(cx, handle, MENU_ITEM);
        settle_until(cx, handle, "the worktree's review", |window| {
            label_of(window, TITLE).is_some()
                && shows(window, "in the side tree")
                && !shows(window, "in the main tree")
        });
    }

    #[gpui_kit::test]
    fn asking_again_returns_to_the_review_at_the_files_as_they_are_now(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.write("notes.txt", "alpha\nbeta\nfirst edit\n");
        let root = tempfile::tempdir().expect("a state directory");
        let handle = open_with_state(cx, root.path());
        open_repository(cx, handle, fixture.path());
        settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
        support::run_command_via(cx, handle, "Review uncommitted changes");
        settle_until(cx, handle, "the review", |window| {
            label_of(window, TITLE).as_deref() == Some("Uncommitted changes")
                && shows(window, "first edit")
        });
        write_finding(cx, handle, "Keep this?");
        click(cx, handle, "proofread-titlebar-repository");
        settle_until(cx, handle, "the repository", |window| {
            window.try_find(TITLE).is_none()
        });
        fixture.write("notes.txt", "alpha\nbeta\nfirst edit\nsecond edit\n");
        tick(cx);
        support::run_command_via(cx, handle, "Review uncommitted changes");
        settle_until(cx, handle, "the same review, updated", |window| {
            shows(window, "second edit") && shows(window, "Findings · 1")
        });
    }
    #[gpui_kit::test]
    fn a_review_that_is_ready_behind_the_settings_waits_until_they_close(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fixture.write("notes.txt", "alpha\nbeta\nfirst edit\n");
        let root = tempfile::tempdir().expect("a state directory");
        let handle = open_with_state(cx, root.path());
        open_repository(cx, handle, fixture.path());
        settle_until(cx, handle, "the row", |window| rows(window).len() == 3);
        cx.update_window(handle, |_, window, cx| {
            support::run_command(window, cx, "Review uncommitted changes");
            window.press("secondary-,", cx);
        })
        .expect("open the settings at once");
        let focused = |window: &Window| {
            window
                .elements()
                .into_iter()
                .rfind(|element| element.focused() == Some(true))
                .map(|element| format!("{:?}", element.path()))
        };
        let is_open = |window: &Window| window.try_find("proofread-settings-pages").is_some();
        let mut keyboard = None;
        for _ in 0..50 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                assert!(is_open(window) && window.try_find(TITLE).is_none());
                let now = focused(window);
                assert!(now.is_some());
                assert_eq!(*keyboard.get_or_insert_with(|| now.clone()), now);
            })
            .expect("the settings");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.update_window(handle, |_, window, cx| window.press("escape", cx))
            .expect("close the settings");
        settle_until(cx, handle, "the review", |window| {
            !is_open(window) && label_of(window, TITLE).as_deref() == Some("Uncommitted changes")
        });
    }
}

/// Too large to be held by the comparison: only the file itself says that it
/// changed.
#[gpui_kit::test]
fn a_large_drawing_on_disk_is_shown_again_when_it_is_updated(cx: &mut TestAppContext) {
    let drawing = |colour: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\">\
             <!--{}--><rect width=\"8\" height=\"4\" fill=\"{colour}\"/></svg>\n",
            "x".repeat(600 * 1024)
        )
    };
    let fixture = Fixture::new();
    fixture.write("a.svg", &drawing("red"));
    fixture.stage("a.svg");
    fixture.commit("Draw");
    fixture.write("a.svg", &drawing("tan"));
    let card = |window: &Window| {
        let card = window.try_find("proofread-file-view/a.svg")?;
        card.label().map(str::to_owned)
    };
    let handle = open(cx, fixture.path());
    settle_until(cx, handle, "the row", |window| rows(window).len() == 4);
    click_row(cx, handle, "Uncommitted changes");
    settle_until(cx, handle, "the drawing", |window| {
        card(window).as_deref() == Some("Picture: 50.0% of the pixels differ")
    });

    // As many bytes as before, and drawn as it was committed.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fixture.write(
        "a.svg",
        &drawing("red").replace("height=\"4\"", "height=\"5\""),
    );
    tick(cx);
    settle_until(cx, handle, "the notice", |window| {
        window.try_find(UPDATE).is_some()
    });
    click(cx, handle, UPDATE);
    settle_until(cx, handle, "the new drawing", |window| {
        card(window).as_deref() == Some("Picture: 12.5% of the pixels differ")
    });
}
