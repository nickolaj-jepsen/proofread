use crate::support;

use std::path::Path;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
    repository: git2::Repository,
    /// The commit whose text holds the word `needle`.
    third: String,
}

impl Fixture {
    /// `commits` commits, a minute apart, each rewriting `notes.txt`. The text
    /// of commit 3 holds the word `needle`.
    fn with_commits(commits: usize) -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            git2::Repository::init_opts(dir.path(), &options).expect("a new repository");
        let mut fixture = Self {
            dir,
            repository,
            third: String::new(),
        };
        for number in 1..=commits {
            let text = match number {
                3 => "the needle\n".to_owned(),
                _ => format!("line {number}\n"),
            };
            let id = fixture.commit(&format!("Change number {number}"), &text, number as i64);
            if number == 3 {
                fixture.third = id;
            }
        }
        fixture
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn commit(&self, subject: &str, text: &str, minute: i64) -> String {
        std::fs::write(self.path().join("notes.txt"), text).expect("a fixture file");
        let mut index = self.repository.index().expect("the index");
        index
            .add_path(Path::new("notes.txt"))
            .expect("stage the file");
        index.write().expect("write the index");
        let tree = self
            .repository
            .find_tree(index.write_tree().expect("a tree"))
            .expect("the tree");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520 + minute * 60, 60),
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
                subject,
                &tree,
                &parents,
            )
            .expect("a fixture commit")
            .to_string()
    }
}

fn settle_until(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    what: &str,
    done: impl FnMut(&gpui_kit::Window) -> bool,
) {
    let reached = support::settle_within(cx, handle, std::time::Duration::from_secs(30), done);
    if reached {
        return;
    }
    let seen = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            format!(
                "summary={:?} notes={:?} shown={:?} rows={:?}",
                summary(window),
                notes(window),
                shown_subject(window),
                rows(window)
            )
        })
        .unwrap_or_else(|error| format!("window gone: {error}"));
    panic!("{what} was not reached within 30 s: {seen}");
}

fn label_of(window: &gpui_kit::Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
}

fn summary(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-search-summary")
}

fn notes(window: &gpui_kit::Window) -> Vec<String> {
    window
        .find_all_by_role(Role::Status)
        .iter()
        .filter(|element| {
            element.path().iter().any(|id| {
                matches!(id, gpui_kit::ElementId::NamedInteger(name, _) if name.as_ref() == "proofread-search-note")
            })
        })
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

fn shown_subject(window: &gpui_kit::Window) -> Option<String> {
    label_of(window, "proofread-commit-subject")
}

fn rows(window: &gpui_kit::Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .map(|row| row.label().unwrap_or_default().to_owned())
        .collect()
}

fn selected_row(window: &gpui_kit::Window) -> Option<String> {
    window
        .find_all_by_role(Role::ListItem)
        .iter()
        .find(|row| row.selected() == Some(true))
        .and_then(|row| row.label().map(str::to_owned))
}

/// Opens the fixture and waits for its newest commit to be shown.
fn opened(cx: &mut TestAppContext, fixture: &Fixture, newest: &str) -> AnyWindowHandle {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    open_in(cx, handle, fixture, newest);
    handle
}

fn open_in(cx: &mut TestAppContext, handle: AnyWindowHandle, fixture: &Fixture, newest: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        support::run_command(window, cx, "switch repository");
        window.render_frame(cx);
        support::click_picker_input(window, cx);
        window.input(fixture.path().to_string_lossy().as_ref(), cx);
        window.click("proofread-repository-open", cx);
    })
    .expect("open the repository");
    settle_until(cx, handle, "the newest commit", |window| {
        shown_subject(window).as_deref() == Some(newest)
    });
}

/// Types into the field after the key that goes to it, and lets the pause
/// before a search pass.
fn search(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str, query: &str) {
    cx.update_window(handle, |_, window, cx| {
        support::focus_list_column(window, cx);
        window.press(key, cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-history-search").focused(),
            Some(true),
            "{key} puts the keyboard in the search field"
        );
        window.input(query, cx);
        window.render_frame(cx);
    })
    .expect("type a search");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
}

/// The rows of the graph that say a search found them.
fn found_rows(window: &gpui_kit::Window) -> Vec<String> {
    rows(window)
        .into_iter()
        .filter(|row| row.ends_with(" · matches the search"))
        .collect()
}

#[gpui_kit::test]
fn a_search_keeps_the_graph_and_enter_goes_to_the_commit_found(cx: &mut TestAppContext) {
    let fixture = Fixture::with_commits(6);
    let handle = opened(cx, &fixture, "Change number 6");

    search(cx, handle, "/", "added:needle");
    settle_until(cx, handle, "the one commit that adds the line", |window| {
        summary(window).as_deref() == Some("1 commit matches")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(rows(window).len(), 6, "every commit stays in the graph");
        let found = found_rows(window);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(" · Change number 3 · "), "{found:?}");
        assert_eq!(
            label_of(window, "proofread-commit-subject").as_deref(),
            Some("Change number 6"),
            "a search shows no other commit by itself"
        );
        window.press("enter", cx);
    })
    .expect("go to the commit found");
    settle_until(cx, handle, "the commit found", |window| {
        shown_subject(window).as_deref() == Some("Change number 3")
    });
    cx.update_window(handle, |_, window, cx| {
        assert!(
            selected_row(window).is_some_and(|row| row.contains(" · Change number 3 · ")),
            "{:?}",
            rows(window)
        );
        assert_eq!(
            window.find("proofread-history-search").focused(),
            Some(true),
            "the keyboard stays in the field, for the next commit found"
        );
        window.press("down", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-history-search").focused(),
            Some(false),
            "Down leaves the field for the list"
        );
        assert_eq!(summary(window).as_deref(), Some("1 commit matches"));
        assert!(
            selected_row(window).is_some_and(|row| row.contains(" · Change number 3 · ")),
            "leaving the field selects no other commit: {:?}",
            selected_row(window)
        );
        window.press("secondary-f", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("proofread-history-search").focused(),
            Some(true)
        );
        window.press("escape", cx);
    })
    .expect("empty the field");
    settle_until(cx, handle, "the history without a search", |window| {
        summary(window).is_none()
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-history-search").focused(),
            Some(false),
            "Escape leaves the field"
        );
        assert_eq!(rows(window).len(), 6);
        assert_eq!(found_rows(window), Vec::<String>::new());
        assert!(
            selected_row(window).is_some_and(|row| row.contains("Change number 3")),
            "the commit stays shown: {:?}",
            selected_row(window)
        );
    })
    .expect("leave the search");
}

#[gpui_kit::test]
fn enter_steps_through_the_commits_found_and_round(cx: &mut TestAppContext) {
    let fixture = Fixture::with_commits(6);
    let handle = opened(cx, &fixture, "Change number 6");

    search(cx, handle, "/", "/number [24]/");
    settle_until(cx, handle, "the two commits", |window| {
        summary(window).as_deref() == Some("2 commits match")
    });
    for (key, subject) in [
        ("enter", "Change number 4"),
        ("enter", "Change number 2"),
        ("enter", "Change number 4"),
        ("shift-enter", "Change number 2"),
        ("shift-enter", "Change number 4"),
    ] {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .expect("step");
        settle_until(cx, handle, &format!("{subject} after {key}"), |window| {
            shown_subject(window).as_deref() == Some(subject)
        });
    }
}

#[gpui_kit::test]
fn only_matches_lists_the_commits_found_on_their_own(cx: &mut TestAppContext) {
    let fixture = Fixture::with_commits(6);
    let handle = opened(cx, &fixture, "Change number 6");

    search(cx, handle, "/", "added:needle");
    settle_until(cx, handle, "the one commit that adds the line", |window| {
        summary(window).as_deref() == Some("1 commit matches")
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-search-only", cx);
        window.render_frame(cx);
        let found = rows(window);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("Change number 3 · "), "{found:?}");
        assert!(found[0].ends_with(" · 1 line"), "{found:?}");
        assert_eq!(
            selected_row(window),
            None,
            "the commit shown is not among them"
        );
        window.click(proofread::identity::search_row(&fixture.third), cx);
    })
    .expect("choose the commit found");
    settle_until(cx, handle, "the commit found", |window| {
        shown_subject(window).as_deref() == Some("Change number 3")
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("proofread-search-only", cx);
        window.render_frame(cx);
        assert_eq!(rows(window).len(), 6, "the graph is back");
        assert_eq!(found_rows(window).len(), 1);
    })
    .expect("the graph again");
}

#[gpui_kit::test]
fn a_commit_found_far_below_the_rows_read_is_read_and_shown(cx: &mut TestAppContext) {
    let fixture = Fixture::with_commits(130);
    let handle = opened(cx, &fixture, "Change number 130");

    search(cx, handle, "/", "\"number 3\" -/number 3\\d/");
    settle_until(cx, handle, "the one old commit", |window| {
        summary(window).as_deref() == Some("1 commit matches")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            found_rows(window),
            Vec::<String>::new(),
            "the commit found is below the rows read"
        );
        window.press("enter", cx);
    })
    .expect("go to the commit found");
    settle_until(cx, handle, "the old commit", |window| {
        shown_subject(window).as_deref() == Some("Change number 3")
    });
    cx.update_window(handle, |_, window, _| {
        let found = found_rows(window);
        assert!(
            found
                .iter()
                .any(|row| row.contains(" · Change number 3 · ")),
            "the list is scrolled to it: {found:?}"
        );
    })
    .expect("the old commit's row");
}

#[gpui_kit::test]
fn a_term_that_cannot_be_asked_is_said_and_the_rest_is_searched(cx: &mut TestAppContext) {
    let fixture = Fixture::with_commits(4);
    let handle = opened(cx, &fixture, "Change number 4");

    search(cx, handle, "/", "number after:soon on:nowhere");
    settle_until(cx, handle, "every commit, by the word", |window| {
        summary(window).as_deref() == Some("4 commits match")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            notes(window),
            [
                "`after:soon` takes a day, as in 2026-12-10, or an age, as in 3d or 2w.",
                "`on:nowhere` is not asked: no branch or tag here has that name.",
            ]
        );
    })
    .expect("read the notes");

    cx.update_window(handle, |_, window, cx| {
        window.press("secondary-f", cx);
        window.input("after:soon", cx);
        window.render_frame(cx);
    })
    .expect("search for nothing usable");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    settle_until(cx, handle, "a search that is not asked", |window| {
        summary(window).as_deref() == Some("Nothing was searched: the search needs a correction.")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(rows(window).len(), 4, "the history stays listed");
    })
    .expect("the history");
}

#[gpui_kit::test]
fn another_repository_starts_with_its_history_and_an_empty_field(cx: &mut TestAppContext) {
    let first = Fixture::with_commits(6);
    let second = Fixture::with_commits(4);
    let handle = opened(cx, &first, "Change number 6");

    search(cx, handle, "/", "added:needle");
    settle_until(cx, handle, "the one commit that adds the line", |window| {
        summary(window).as_deref() == Some("1 commit matches")
    });

    open_in(cx, handle, &second, "Change number 4");
    settle_until(cx, handle, "the second repository's history", |window| {
        rows(window).len() == 4
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(summary(window), None);
        assert_eq!(
            window.find("proofread-history-search").value(),
            Some(""),
            "what was sought in the first repository is not asked of the second"
        );
    })
    .expect("the second repository");
}

#[gpui_kit::test]
fn a_sidebar_row_narrows_the_search_to_its_branch_and_back(cx: &mut TestAppContext) {
    let fixture = Fixture::with_commits(6);
    let third = git2::Oid::from_str(&fixture.third).expect("the third commit's id");
    fixture
        .repository
        .reference(
            "refs/heads/early",
            third,
            false,
            "a branch at the third commit",
        )
        .expect("a branch");
    let handle = opened(cx, &fixture, "Change number 6");
    let button = "proofread-sidebar-on/refs/heads/early";

    search(cx, handle, "/", "number");
    settle_until(cx, handle, "every commit, by the word", |window| {
        summary(window).as_deref() == Some("6 commits match")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find(button).label(),
            Some("Search only commits on early")
        );
        // The button is drawn while its row is under the pointer.
        window.hover("proofread-sidebar-ref/refs/heads/early", cx);
        window.render_frame(cx);
        window.click(button, cx);
    })
    .expect("narrow the search");
    settle_until(cx, handle, "the commits on the branch", |window| {
        summary(window).as_deref() == Some("3 commits match")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-history-search").value(),
            Some("number on:early")
        );
        assert_eq!(
            window.find(button).label(),
            Some("Stop searching only commits on early")
        );
        window.click(button, cx);
    })
    .expect("widen the search again");
    settle_until(cx, handle, "every commit again", |window| {
        summary(window).as_deref() == Some("6 commits match")
    });
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(
            window.find("proofread-history-search").value(),
            Some("number")
        );
        // The key of the sidebar's row does the same, from an empty field too.
        window.press("secondary-f", cx);
        window.press("escape", cx);
        window.click("proofread-sidebar-ref/refs/heads/early", cx);
        window.press("/", cx);
    })
    .expect("the row's key");
    settle_until(cx, handle, "the branch's commits, by the key", |window| {
        summary(window).as_deref() == Some("3 commits match")
    });
    cx.update_window(handle, |_, window, _| {
        assert_eq!(
            window.find("proofread-history-search").value(),
            Some("on:early")
        );
    })
    .expect("the field");
}

#[gpui_kit::test]
fn the_search_is_offered_only_where_a_history_is(cx: &mut TestAppContext) {
    cx.update(proofread::init);
    let (handle, _view) = support::open_app(cx, support::Entry::Default);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let row = support::command_label(window, cx, "search commits", "search-history")
            .expect("the command is listed");
        assert!(
            row.contains("Show the history of an open repository first."),
            "{row}"
        );
    })
    .expect("ask the palette");
}
