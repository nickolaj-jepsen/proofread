use std::collections::BTreeMap;

use proofread_github_standin::{ActBehavior, GivenReaction};

use super::*;
use gpui_kit::test::TestEventExt as _;

const CARD: &str = "proofread-thread/github/1001";
const RESOLVE: &str = "proofread-thread-resolve/github/1001";
const FOLDED: &str = "proofread-thread-folded/github/1001";

fn reviewer_of(
    cx: &mut TestAppContext,
    discussion: Discussion,
) -> (
    GitHub,
    Environment,
    AnyWindowHandle,
    Entity<proofread::Proofread>,
) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion);
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| window.try_find(CARD).is_some());
    (github, environment, handle, view)
}

fn seen(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> Option<String> {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        label_of(window, id)
    })
    .unwrap()
}

fn choose(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    click_by_id(cx, handle, "proofread-thread-heading/github/1001");
}

fn in_menu(cx: &mut TestAppContext, handle: AnyWindowHandle, item: &str) {
    cx.update_window(handle, |_, window, cx| {
        let center = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|found| found.label() == Some(item))
            .unwrap_or_else(|| panic!("{item} is in the menu"))
            .bounds()
            .center();
        window.pointer_down(center, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(center, gpui_kit::MouseButton::Left, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_thread_is_resolved_by_one_click_and_shown_so_only_once_github_says_so(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    assert_eq!(
        seen(cx, handle, RESOLVE),
        None,
        "an unselected thread has no Resolve"
    );
    choose(cx, handle);
    assert_eq!(
        seen(cx, handle, RESOLVE).as_deref(),
        Some("Resolve this thread on GitHub")
    );
    // Looked at before the work the click queued has run.
    cx.update_window(handle, |_, window, cx| window.click(RESOLVE, cx))
        .unwrap();
    assert_eq!(
        seen(cx, handle, RESOLVE).as_deref(),
        Some("Resolving this thread on GitHub")
    );
    assert_eq!(
        seen(cx, handle, FOLDED),
        None,
        "nothing says it is resolved yet"
    );
    settle_until(cx, handle, |window| window.try_find(FOLDED).is_some());
    let folded = seen(cx, handle, FOLDED).unwrap();
    assert!(
        folded.starts_with("Resolved. grace: Why two readers here?") && folded.contains("by "),
        "{folded}"
    );
    let writes = github.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(
        writes[0]
            .document()
            .is_some_and(|document| document.contains("resolveReviewThread")),
        "{writes:?}"
    );

    click_by_id(cx, handle, "proofread-thread-collapse/github/1001");
    assert_eq!(
        seen(cx, handle, RESOLVE).as_deref(),
        Some("Unresolve this thread on GitHub"),
        "a resolved thread opens and can be taken back"
    );
    click_by_id(cx, handle, RESOLVE);
    settle_until(cx, handle, |window| {
        label_of(window, RESOLVE).as_deref() == Some("Resolve this thread on GitHub")
    });
    assert_eq!(github.writes().len(), 2);
}

#[gpui_kit::test]
fn a_refused_resolve_says_what_github_said_and_the_thread_stays_open(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    github.on_act(ActBehavior::Forbid);
    choose(cx, handle);
    click_by_id(cx, handle, RESOLVE);
    let notice = "proofread-thread-notice/github/1001/0";
    settle_until(cx, handle, |window| window.try_find(notice).is_some());
    let words = seen(cx, handle, notice).unwrap();
    assert!(
        words.starts_with("Not resolved. ")
            && words.contains("needs \u{201c}Contents: read and write\u{201d}")
            && words.contains("Resource not accessible by personal access token"),
        "{words}"
    );
    assert_eq!(seen(cx, handle, FOLDED), None);
    assert_eq!(
        seen(cx, handle, "proofread-thread-collapse/github/1001"),
        None,
        "a refusal cannot be folded out of sight"
    );
    cx.update_window(handle, |_, window, cx| {
        click_on_card(window, cx, "proofread-thread-notice-dismiss/github/1001/0")
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(seen(cx, handle, notice), None);
    assert_eq!(
        seen(cx, handle, RESOLVE).as_deref(),
        Some("Resolve this thread on GitHub")
    );
}

#[gpui_kit::test]
fn a_resolve_with_no_answer_is_said_to_be_unknown_and_the_threads_are_read_again(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    github.on_act(ActBehavior::Drop);
    let reads = |github: &GitHub| {
        github
            .received()
            .iter()
            .filter(|request| {
                request
                    .document()
                    .is_some_and(|text| text.starts_with("query"))
            })
            .count()
    };
    let before = reads(&github);
    choose(cx, handle);
    click_by_id(cx, handle, RESOLVE);
    settle_until(cx, handle, |window| {
        window
            .try_find("proofread-thread-notice/github/1001/0")
            .is_some()
    });
    settle_until(cx, handle, |_| reads(&github) > before);
    settle_until(cx, handle, |window| {
        label_of(window, "proofread-thread-notice/github/1001/0")
            .is_some_and(|words| words.contains("the change was not made"))
            && label_of(window, RESOLVE).as_deref() == Some("Resolve this thread on GitHub")
    });
    assert_eq!(github.writes().len(), 1, "it is not sent again by itself");
}

#[gpui_kit::test]
fn a_resolve_that_was_made_without_an_answer_is_shown_once_the_threads_are_read_again(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    github.on_act(ActBehavior::AcceptThenDrop);
    choose(cx, handle);
    click_by_id(cx, handle, RESOLVE);
    settle_until(cx, handle, |window| window.try_find(FOLDED).is_some());
    assert_eq!(
        seen(cx, handle, "proofread-thread-notice/github/1001/0"),
        None,
        "nothing says it was not resolved"
    );
    assert_eq!(github.writes().len(), 1);
}

#[gpui_kit::test]
fn a_reply_can_resolve_its_thread(cx: &mut TestAppContext) {
    reply_and_resolve(cx, false);
}

#[gpui_kit::test]
fn a_posted_reply_whose_resolve_is_refused_says_both(cx: &mut TestAppContext) {
    reply_and_resolve(cx, true);
}

fn reply_and_resolve(cx: &mut TestAppContext, refused: bool) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    if refused {
        github.on_act(ActBehavior::Forbid);
    }
    start_reply(cx, handle, REPLY);
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    let post = |cx: &mut TestAppContext| seen(cx, handle, "proofread-reply-post").unwrap();
    assert!(
        !post(cx).contains("resolve"),
        "a reply leaves the thread as it is unless asked"
    );
    click_by_id(cx, handle, "proofread-reply-also-resolve");
    assert!(post(cx).starts_with("Post this reply and resolve the thread on GitHub"));
    click_by_id(cx, handle, "proofread-reply-post");
    if refused {
        let notice = "proofread-thread-notice/github/1001/0";
        settle_until(cx, handle, |window| window.try_find(notice).is_some());
        let words = seen(cx, handle, notice).unwrap();
        assert!(
            words.starts_with("Reply posted, but the thread was not resolved. "),
            "{words}"
        );
        assert!(
            seen(cx, handle, CARD)
                .unwrap()
                .contains("Reply sent to GitHub"),
            "the reply itself went out"
        );
    } else {
        settle_until(cx, handle, |window| window.try_find(FOLDED).is_some());
    }
    let writes = github.writes();
    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(writes[0].target, THREAD_PATH);
    assert!(writes[1].document().is_some());
}

#[gpui_kit::test]
fn a_reply_that_is_not_posted_resolves_nothing(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    github.on_reply(proofread_github_standin::ReplyBehavior::Reject(422));
    start_reply(cx, handle, REPLY);
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    click_by_id(cx, handle, "proofread-reply-also-resolve");
    post_and_wait_for_problem(cx, handle);
    let writes = github.writes();
    assert!(
        writes.iter().all(|write| write.document().is_none()),
        "{writes:?}"
    );
}

#[gpui_kit::test]
fn a_reaction_is_added_and_taken_back_by_one_click_each(cx: &mut TestAppContext) {
    let given = |by: &str| GivenReaction {
        comment: 1002,
        key: "HEART",
        by: by.to_owned(),
    };
    let (github, _environment, handle, _view) = reviewer_of(
        cx,
        Discussion {
            reactions: vec![given("ada"), given("linus")],
            ..discussion()
        },
    );
    let heart = "proofread-thread-reaction-HEART/github/1001/1002";
    let hearts = seen(cx, handle, heart).unwrap();
    assert!(
        hearts.contains("ada") && hearts.contains("linus") && !hearts.contains("yours"),
        "{hearts}"
    );
    choose(cx, handle);
    click_by_id(cx, handle, heart);
    settle_until(cx, handle, |window| {
        label_of(window, heart).is_some_and(|label| label.contains("yours"))
    });
    click_by_id(cx, handle, heart);
    settle_until(cx, handle, |window| {
        label_of(window, heart).is_some_and(|label| !label.contains("yours"))
    });

    let rocket = "proofread-thread-reaction-ROCKET/github/1001/1001";
    assert_eq!(
        seen(cx, handle, rocket),
        None,
        "only what was given is shown"
    );
    click_by_id(cx, handle, "proofread-thread-react/github/1001/1001");
    click_by_id(cx, handle, "proofread-thread-react/github/1001/1001/ROCKET");
    settle_until(cx, handle, |window| window.try_find(rocket).is_some());
    let writes = github.writes();
    assert_eq!(writes.len(), 3, "{writes:?}");
    assert!(writes.iter().all(|write| write.document().is_some()));
}

#[gpui_kit::test]
fn without_an_account_nothing_is_called_unresolved_and_nothing_can_be_changed(
    cx: &mut TestAppContext,
) {
    let (github, _environment, handle, _view) = open_with_discussion(cx);
    settle_until(cx, handle, |window| window.try_find(CARD).is_some());
    choose(cx, handle);
    assert_eq!(seen(cx, handle, RESOLVE), None);
    assert_eq!(
        seen(cx, handle, "proofread-thread-react/github/1001/1001"),
        None
    );
    open_threads_tab(cx, handle);
    assert_eq!(
        seen(cx, handle, "proofread-threads-heading").as_deref(),
        Some("3 GitHub threads")
    );
    assert_eq!(seen(cx, handle, "proofread-threads-unresolved"), None);
    assert!(
        github
            .received()
            .iter()
            .all(|request| request.target != "/graphql"),
        "the state is asked for only with an account"
    );
}

#[gpui_kit::test]
fn threads_whose_state_cannot_be_read_are_still_shown(cx: &mut TestAppContext) {
    let github =
        GitHub::serving([pull_request()]).with_discussion("octo", "proofread", 12, discussion());
    github.fail_graphql(Some(502));
    let environment = Environment::new(github.url());
    let (handle, view) = open(cx, &environment);
    connect_account(cx, &view, TOKEN);
    cx.update_window(handle, |_, window, cx| {
        open_pull_request(window, cx, PR_URL)
    })
    .unwrap();
    settle_until(cx, handle, |window| window.try_find(CARD).is_some());
    choose(cx, handle);
    assert_eq!(seen(cx, handle, RESOLVE), None);
    assert!(seen(cx, handle, "proofread-thread-reply/github/1001").is_some());
}

#[gpui_kit::test]
fn the_threads_tab_the_counts_and_t_go_by_what_is_unresolved(cx: &mut TestAppContext) {
    let (_github, _environment, handle, _view) = reviewer_of(
        cx,
        Discussion {
            resolved: BTreeMap::from([(1003, "linus".to_owned())]),
            ..discussion()
        },
    );
    open_threads_tab(cx, handle);
    assert_eq!(
        seen(cx, handle, "proofread-threads-heading").as_deref(),
        Some("2 of 3 GitHub threads unresolved")
    );
    assert_eq!(
        seen(cx, handle, "proofread-threads-unresolved").as_deref(),
        Some("Unresolved · 2")
    );
    assert_eq!(
        seen(cx, handle, "proofread-threads-resolved").as_deref(),
        Some("Resolved · 1")
    );
    cx.update_window(handle, |_, window, _| {
        assert!(
            labels_of(window, Role::Tab).contains(&"Threads · 2".to_owned()),
            "{:?}",
            labels_of(window, Role::Tab)
        );
    })
    .unwrap();
    let mut said = Vec::new();
    for _ in 0..3 {
        press(cx, handle, "t");
        said.push(
            cx.update_window(handle, |_, window, _| {
                labels_of(window, Role::Status)
                    .into_iter()
                    .find(|label| label.starts_with("GitHub thread "))
                    .unwrap_or_default()
            })
            .unwrap(),
        );
    }
    assert!(
        said[0].starts_with("GitHub thread 1 of 2 unresolved: "),
        "{said:?}"
    );
    assert!(
        said[1].starts_with("GitHub thread 2 of 2 unresolved: "),
        "{said:?}"
    );
    assert!(
        said[2].starts_with("GitHub thread 1 of 2 unresolved: ")
            && said[2].contains("Back at the first thread"),
        "{said:?}"
    );
    assert!(
        said.iter().all(|note| !note.contains("docs/notes.md")),
        "{said:?}"
    );
}

#[gpui_kit::test]
fn a_thread_folds_to_one_line_and_opens_when_it_is_chosen(cx: &mut TestAppContext) {
    let (_github, _environment, handle, _view) = reviewer_of(cx, discussion());
    click_by_id(cx, handle, "proofread-thread-collapse/github/1001");
    let folded = seen(cx, handle, FOLDED).unwrap();
    assert!(
        folded.starts_with("ada: Because the second reads the cache. · 2 comments · "),
        "the latest words, the count and the age: {folded}"
    );
    assert_eq!(
        seen(cx, handle, "proofread-thread-comment/github/1001/1001"),
        None
    );
    click_by_id(cx, handle, FOLDED);
    assert_eq!(seen(cx, handle, FOLDED), None);
    assert!(seen(cx, handle, "proofread-thread-comment/github/1001/1001").is_some());
}

#[gpui_kit::test]
fn a_comment_says_who_the_author_is_what_lines_it_is_on_and_that_it_was_edited(
    cx: &mut TestAppContext,
) {
    let (_github, _environment, handle, _view) = reviewer_of(
        cx,
        Discussion {
            starts: BTreeMap::from([(1001, 1), (1002, 1)]),
            edited: vec![1002],
            ..discussion()
        },
    );
    assert_eq!(
        seen(cx, handle, "proofread-thread-heading/github/1001").as_deref(),
        Some("Thread on GitHub · lines 1–2 · 2 comments")
    );
    let edited = seen(cx, handle, "proofread-thread-comment/github/1001/1002").unwrap();
    assert!(edited.contains(", edited): "), "{edited}");
    assert_eq!(
        seen(
            cx,
            handle,
            "proofread-thread-comment-author/github/1001/1002"
        )
        .as_deref(),
        Some("Author of the pull request")
    );
    assert_eq!(
        seen(
            cx,
            handle,
            "proofread-thread-comment-author/github/1001/1001"
        ),
        None
    );
}

#[gpui_kit::test]
fn quoting_a_comment_starts_a_reply_and_keeps_what_was_written(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    start_reply(cx, handle, "Before.");
    click_by_id(cx, handle, "proofread-thread-comment-more/github/1001/1002");
    in_menu(cx, handle, "Quote in reply");
    type_text(cx, handle, "After.");
    let text = cx
        .update_window(handle, |_, window, _| {
            window
                .find_all_by_role(Role::MultilineTextInput)
                .into_iter()
                .find(|input| input.label() == Some("Reply text"))
                .and_then(|field| field.value().map(str::to_owned))
        })
        .unwrap();
    assert_eq!(
        text.as_deref(),
        Some("Before.\n\n> Because the second reads the cache.\n\nAfter.")
    );
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn quoting_takes_back_a_reply_that_was_ready_to_post(cx: &mut TestAppContext) {
    let (github, _environment, handle, _view) = reviewer_of(cx, discussion());
    start_reply(cx, handle, "Before.");
    press(cx, handle, "secondary-enter");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-confirmation").is_some()
    });
    click_by_id(cx, handle, "proofread-thread-comment-more/github/1001/1002");
    in_menu(cx, handle, "Quote in reply");
    cx.update_window(handle, |_, window, _| {
        assert!(window.try_find("proofread-reply-confirmation").is_none());
        let field = window
            .find_all_by_role(Role::MultilineTextInput)
            .into_iter()
            .find(|input| input.label() == Some("Reply text"))
            .expect("the field is back");
        assert!(
            field
                .value()
                .is_some_and(|text| text.contains("> Because the second"))
        );
    })
    .unwrap();
    assert!(github.writes().is_empty());
}

#[gpui_kit::test]
fn a_suggestion_is_shown_against_the_lines_it_replaces(cx: &mut TestAppContext) {
    let mut discussion = discussion();
    discussion.review_comments[1].body = "Maybe:\n```suggestion\nlet cache = read();\n```";
    let (_github, _environment, handle, _view) = reviewer_of(cx, discussion);
    let suggested = "proofread-thread-comment-body/github/1001/1002/1/suggestion";
    assert_eq!(
        seen(cx, handle, suggested).as_deref(),
        Some("Suggested change: let cache = read();, in place of: fn two_reader() {}")
    );
    click_by_id(
        cx,
        handle,
        "proofread-thread-comment-body/github/1001/1002/1/copy",
    );
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("let cache = read();".to_owned())
    );
}

/// A thread taller than the window, read down to its Reply and Resolve.
fn read_to_the_end_of_a_long_thread(
    cx: &mut TestAppContext,
) -> (GitHub, Environment, AnyWindowHandle) {
    let mut long = discussion();
    long.review_comments[1].body = Box::leak(
        vec!["One more paragraph."; 60]
            .join("\n\n")
            .into_boxed_str(),
    );
    let (github, environment, handle, _view) = reviewer_of(cx, long);
    choose(cx, handle);
    for _ in 0..80 {
        if is_in_view(cx, handle, RESOLVE) {
            return (github, environment, handle);
        }
        cx.update_window(handle, |_, window, cx| {
            window.scroll(
                "diff-body",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(-120.),
                )),
                cx,
            );
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    panic!("the end of the thread is never in view");
}

fn is_in_view(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> bool {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let body = window.find("diff-body").bounds();
        window.try_find(id.to_owned()).is_some_and(|found| {
            found.bounds().top() >= body.top() && found.bounds().bottom() <= body.bottom()
        })
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_end_of_a_long_thread_stays_in_view_when_a_reply_is_opened_there(cx: &mut TestAppContext) {
    let (_github, _environment, handle) = read_to_the_end_of_a_long_thread(cx);
    click_by_id(cx, handle, "proofread-thread-reply/github/1001");
    settle_until(cx, handle, |window| {
        window.try_find("proofread-reply-editor").is_some()
    });
    for _ in 0..4 {
        seen(cx, handle, CARD);
        cx.run_until_parked();
    }
    assert!(is_in_view(cx, handle, "proofread-reply-editor"));
}

#[gpui_kit::test]
fn a_long_thread_resolved_from_its_end_leaves_its_folded_row_in_view(cx: &mut TestAppContext) {
    let (_github, _environment, handle) = read_to_the_end_of_a_long_thread(cx);
    click_by_id(cx, handle, RESOLVE);
    settle_until(cx, handle, |window| window.try_find(FOLDED).is_some());
    for _ in 0..4 {
        seen(cx, handle, CARD);
        cx.run_until_parked();
    }
    assert!(is_in_view(cx, handle, FOLDED));
    cx.update_window(handle, |_, window, _| {
        let pinned = window.find("proofread-file-path/src/lib.rs").bounds();
        let folded = window.find(FOLDED).bounds();
        assert!(
            folded.top() >= pinned.bottom(),
            "the pinned header covers the row: {folded:?} under {pinned:?}"
        );
    })
    .unwrap();
}
