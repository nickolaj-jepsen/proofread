mod support;

use proofread_git::{
    HISTORY_SEARCH_LIMIT, HiddenRefs, HistoryMatch, HistoryScope, HistorySearch, HistorySearchPage,
    search_history,
};
use support::{AUTHORED_SECONDS, Change, Fixture};

const NOW: i64 = AUTHORED_SECONDS + 3600;
const A_DAY: i64 = 86_400;

fn everything() -> HistoryScope<'static> {
    static NOTHING_HIDDEN: HiddenRefs = HiddenRefs::new();
    HistoryScope::Visible {
        hidden: &NOTHING_HIDDEN,
    }
}

/// Every match of a search, read part after part, and how many parts it took.
fn read(
    fixture: &Fixture,
    scope: HistoryScope<'_>,
    search: &HistorySearch,
) -> (Vec<HistoryMatch>, usize) {
    let mut matches = Vec::new();
    let mut after: Option<String> = None;
    let mut parts = 0;
    loop {
        let page = search_history(
            fixture.path(),
            scope,
            search,
            after.as_deref(),
            HISTORY_SEARCH_LIMIT,
        )
        .expect("a readable part of the search");
        parts += 1;
        assert_eq!(page.unread(), 0, "every commit could be looked into");
        matches.extend(page.matches().iter().cloned());
        match page.next() {
            Some(next) => after = Some(next.to_owned()),
            None => {
                assert_eq!(page.searched(), page.total());
                return (matches, parts);
            }
        }
    }
}

fn matches(fixture: &Fixture, query: &str) -> Vec<HistoryMatch> {
    read(fixture, everything(), &HistorySearch::new(query, NOW, 0)).0
}

/// The subjects a query finds, sorted: commits of one second have no order of
/// their own between two branches.
fn finds(fixture: &Fixture, query: &str) -> Vec<String> {
    subjects(&matches(fixture, query))
}

fn subjects(matches: &[HistoryMatch]) -> Vec<String> {
    let mut subjects: Vec<String> = matches
        .iter()
        .map(|found| found.entry().subject().to_owned())
        .collect();
    subjects.sort();
    subjects
}

/// A base, one commit on `topic` and one on `main`, and their merge on `main`.
fn merged() -> Fixture {
    let fixture = Fixture::empty();
    let base = fixture.commit_tree(
        "Base",
        fixture.tree(&[("a.txt", "a\n")]),
        &[],
        Some("refs/heads/main"),
    );
    let topic = fixture.commit_tree(
        "Topic work",
        fixture.tree(&[("a.txt", "a\n"), ("topic.txt", "needle\n")]),
        &[base],
        Some("refs/heads/topic"),
    );
    let main = fixture.commit_tree(
        "Main work",
        fixture.tree(&[("a.txt", "a\n"), ("main.txt", "main\n")]),
        &[base],
        Some("refs/heads/main"),
    );
    fixture.commit_tree(
        "Merge topic",
        fixture.tree(&[
            ("a.txt", "a\n"),
            ("main.txt", "main\n"),
            ("topic.txt", "needle\n"),
        ]),
        &[main, topic],
        Some("refs/heads/main"),
    );
    fixture
}

#[test]
fn words_are_looked_for_in_the_message_of_every_commit_not_only_a_page_of_them() {
    let fixture = Fixture::empty();
    let old = fixture.commit(
        "Fix the flaky reader\n\nThe watcher raced the first read.\n",
        &[Change::Text("notes.txt", "0\n")],
    );
    for number in 1..=60 {
        fixture.commit(
            &format!("Tidy part {number}"),
            &[Change::OwnedText("notes.txt", format!("{number}\n"))],
        );
    }

    let found = matches(&fixture, "flaky");
    assert_eq!(subjects(&found), ["Fix the flaky reader"]);
    let [flaky] = found[0].subject() else {
        panic!("one place in the subject: {:?}", found[0].subject());
    };
    assert_eq!(*flaky, 8..13);
    assert_eq!(found[0].entry().oid(), old.to_string());
    assert_eq!(found[0].lines(), 0, "no content was asked for");

    let in_the_description = matches(&fixture, "raced");
    assert_eq!(subjects(&in_the_description), ["Fix the flaky reader"]);
    assert!(in_the_description[0].subject().is_empty());

    assert_eq!(finds(&fixture, "Flaky"), [] as [&str; 0]);
    assert_eq!(
        finds(&fixture, &old.to_string()[..8]),
        ["Fix the flaky reader"]
    );
    assert_eq!(finds(&fixture, "tidy -/part [1-5]?\\d$/").len(), 1);
    assert_eq!(
        finds(&fixture, "").len(),
        61,
        "nothing asked, nothing left out"
    );
}

#[test]
fn matches_are_listed_newest_first() {
    let fixture = Fixture::empty();
    for subject in ["Read one", "Write", "Read two"] {
        fixture.commit(subject, &[Change::Text("notes.txt", subject)]);
    }
    let found = matches(&fixture, "read");
    let subjects: Vec<&str> = found.iter().map(|found| found.entry().subject()).collect();
    assert_eq!(subjects, ["Read two", "Read one"]);
}

#[test]
fn a_search_is_read_in_parts_and_each_part_says_where_the_next_begins() {
    let fixture = Fixture::empty();
    for number in 1..=5 {
        fixture.commit(
            &format!("Step {number}"),
            &[Change::OwnedText("notes.txt", format!("{number}\n"))],
        );
    }
    let search = HistorySearch::new("step", NOW, 0);
    let part = |after: Option<&str>| {
        search_history(fixture.path(), everything(), &search, after, 2).expect("a part")
    };

    let first = part(None);
    assert_eq!(subjects(first.matches()), ["Step 4", "Step 5"]);
    assert_eq!((first.searched(), first.total()), (2, 5));
    let second = part(first.next());
    assert_eq!(subjects(second.matches()), ["Step 2", "Step 3"]);
    assert_eq!((second.searched(), second.total()), (4, 5));
    let last = part(second.next());
    assert_eq!(subjects(last.matches()), ["Step 1"]);
    assert_eq!((last.searched(), last.total()), (5, 5));
    assert_eq!(last.next(), None);

    let moved = search_history(
        fixture.path(),
        everything(),
        &search,
        Some("0123456789012345678901234567890123456789"),
        2,
    )
    .expect_err("a commit the history does not hold is nowhere to go on from");
    assert!(moved.message().contains("history changed"), "{moved}");
}

#[test]
fn content_is_looked_for_in_the_lines_a_commit_adds_and_removes() {
    let fixture = Fixture::empty();
    fixture.commit(
        "Read a value",
        &[Change::Text(
            "src/reader.rs",
            "fn read() {\n    value.unwrap()\n}\n",
        )],
    );
    fixture.commit(
        "Stop panicking",
        &[Change::Text(
            "src/reader.rs",
            "fn read() {\n    value.unwrap_or_default()\n}\n",
        )],
    );
    fixture.commit(
        "Explain",
        &[
            Change::Text("docs/notes.md", "unwrap is gone\r\n"),
            Change::Bytes("docs/picture.bin", b"\0unwrap_or_default\0"),
        ],
    );

    assert_eq!(
        finds(&fixture, "added:unwrap_or_default"),
        ["Stop panicking"]
    );
    assert_eq!(finds(&fixture, "removed:unwrap"), ["Stop panicking"]);
    assert_eq!(
        finds(&fixture, "content:unwrap"),
        ["Explain", "Read a value", "Stop panicking"]
    );
    assert_eq!(finds(&fixture, "content:unwrap path:docs/**"), ["Explain"]);
    assert_eq!(
        finds(&fixture, "added:unwrap -path:docs/**"),
        ["Read a value", "Stop panicking"]
    );
    assert_eq!(finds(&fixture, "added:unwrap -removed:unwrap").len(), 2);
    assert_eq!(finds(&fixture, "added:/gone$/"), ["Explain"]);
    assert_eq!(
        finds(&fixture, "content:unwrap panicking"),
        ["Stop panicking"]
    );
    assert_eq!(finds(&fixture, "added:\"fn read\" added:value").len(), 1);

    let lines = |query: &str| -> Vec<usize> {
        matches(&fixture, query)
            .iter()
            .map(HistoryMatch::lines)
            .collect()
    };
    assert_eq!(
        lines("content:unwrap"),
        [1, 2, 1],
        "the line taken out and the line put in"
    );
    assert_eq!(lines("path:src/**"), [0, 0], "no content was asked for");
}

#[test]
fn a_file_that_only_moved_adds_and_removes_no_line() {
    let fixture = Fixture::empty();
    let text = "fn first() {}\nfn second() {}\nfn third() {}\nfn fourth() {}\n";
    fixture.commit("Write it", &[Change::Text("old.rs", text)]);
    fixture.commit(
        "Move it",
        &[Change::Delete("old.rs"), Change::Text("new.rs", text)],
    );

    assert_eq!(finds(&fixture, "added:second"), ["Write it"]);
    assert_eq!(finds(&fixture, "removed:second"), [] as [&str; 0]);
    assert_eq!(finds(&fixture, "path:old.rs"), ["Move it", "Write it"]);
    assert_eq!(finds(&fixture, "path:new.rs"), ["Move it"]);
    assert_eq!(
        finds(&fixture, "path:*.rs -path:new.rs"),
        ["Move it", "Write it"]
    );
    assert_eq!(finds(&fixture, "path:*.md"), [] as [&str; 0]);
}

#[test]
fn a_merge_is_found_by_what_it_says_and_never_by_what_it_brings_in() {
    let fixture = merged();

    assert_eq!(finds(&fixture, "is:merge"), ["Merge topic"]);
    assert_eq!(finds(&fixture, "-is:merge").len(), 3);
    assert_eq!(finds(&fixture, "added:needle"), ["Topic work"]);
    assert_eq!(finds(&fixture, "path:topic.txt"), ["Topic work"]);
    assert_eq!(finds(&fixture, "is:merge path:topic.txt"), [] as [&str; 0]);
}

#[test]
fn on_keeps_the_commits_a_branch_or_tag_holds() {
    let fixture = merged();
    let topic = fixture
        .repository()
        .refname_to_id("refs/heads/topic")
        .expect("the topic branch");
    fixture
        .repository()
        .reference("refs/tags/v1", topic, false, "a tag")
        .expect("a tag on the topic");

    assert_eq!(finds(&fixture, "on:topic"), ["Base", "Topic work"]);
    assert_eq!(
        finds(&fixture, "on:refs/heads/topic"),
        ["Base", "Topic work"]
    );
    assert_eq!(finds(&fixture, "on:v1 work"), ["Topic work"]);
    assert_eq!(finds(&fixture, "-on:topic"), ["Main work", "Merge topic"]);
    assert_eq!(finds(&fixture, "on:main -on:topic work"), ["Main work"]);
    assert_eq!(finds(&fixture, "on:topic on:main").len(), 4, "one of them");

    let page = search_history(
        fixture.path(),
        everything(),
        &HistorySearch::new("on:nowhere -on:gone on:topic", NOW, 0),
        None,
        HISTORY_SEARCH_LIMIT,
    )
    .expect("a search");
    assert_eq!(page.unknown_refs(), ["nowhere", "gone"]);
    assert_eq!(subjects(page.matches()), ["Base", "Topic work"]);
}

#[test]
fn a_scope_bounds_what_is_searched() {
    let fixture = Fixture::empty();
    let base = fixture.commit_tree(
        "Base",
        fixture.tree(&[("a.txt", "a\n")]),
        &[],
        Some("refs/heads/main"),
    );
    for (subject, reference) in [
        ("Only on topic", "refs/heads/topic"),
        ("Only on main", "refs/heads/main"),
    ] {
        fixture.commit_tree(
            subject,
            fixture.tree(&[("a.txt", subject)]),
            &[base],
            Some(reference),
        );
    }
    let search = HistorySearch::new("only", NOW, 0);
    let within = |scope: HistoryScope<'_>| subjects(&read(&fixture, scope, &search).0);

    assert_eq!(within(everything()), ["Only on main", "Only on topic"]);
    assert_eq!(
        within(HistoryScope::Ref("refs/heads/topic")),
        ["Only on topic"]
    );
    let hidden = HiddenRefs::from_parts(["refs/heads/topic".to_owned()], []);
    assert_eq!(
        within(HistoryScope::Visible { hidden: &hidden }),
        ["Only on main"]
    );
}

#[test]
fn reviewed_commits_are_the_ones_a_finished_review_covered() {
    let fixture = Fixture::empty();
    let ids: Vec<String> = ["One", "Two", "Three", "Four"]
        .into_iter()
        .map(|subject| {
            fixture
                .commit(subject, &[Change::Text("notes.txt", subject)])
                .to_string()
        })
        .collect();
    let finds = |query: &str, search: &dyn Fn(HistorySearch) -> HistorySearch| {
        let search = search(HistorySearch::new(query, NOW, 0));
        subjects(&read(&fixture, everything(), &search).0)
    };
    let covered = |search: HistorySearch| search.reviewed(&ids[0], &ids[2]);

    assert_eq!(finds("is:reviewed", &covered), ["Three", "Two"]);
    assert_eq!(finds("is:unreviewed", &covered), ["Four", "One"]);
    assert_eq!(finds("-is:reviewed", &covered), ["Four", "One"]);
    assert_eq!(finds("is:reviewed", &|search| search).len(), 0);
    let elsewhere = |search: HistorySearch| {
        search
            .reviewed(&ids[0], "0123456789012345678901234567890123456789")
            .reviewed("not a commit", &ids[3])
    };
    assert_eq!(
        finds("is:reviewed", &elsewhere).len(),
        0,
        "a review of commits this repository does not hold covers none of its own"
    );
}

#[test]
fn the_author_and_the_day_are_asked_of_each_commit() {
    let fixture = Fixture::empty();
    let commit = |author: &str, seconds: i64, subject: &str| {
        let repository = fixture.repository();
        let signature =
            git2::Signature::new(author, "someone@example.com", &git2::Time::new(seconds, 0))
                .expect("a signature");
        let tree = repository
            .find_tree(fixture.tree(&[("notes.txt", subject)]))
            .expect("a tree");
        let parent = fixture
            .head_oid()
            .map(|oid| repository.find_commit(oid).expect("the tip"));
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                subject,
                &tree,
                &parents,
            )
            .expect("a commit");
    };
    commit("Grace Hopper", NOW - 5 * A_DAY, "Long ago");
    commit("Ada Lovelace", NOW - 3600, "Just now");

    assert_eq!(finds(&fixture, "author:grace"), ["Long ago"]);
    assert_eq!(finds(&fixture, "-author:grace"), ["Just now"]);
    assert_eq!(finds(&fixture, "author:grace author:ada").len(), 2);
    assert_eq!(finds(&fixture, "after:2d"), ["Just now"]);
    assert_eq!(finds(&fixture, "before:2d"), ["Long ago"]);
    assert_eq!(finds(&fixture, "after:1w before:2024-03-01"), ["Long ago"]);
}

#[test]
fn a_search_for_content_hands_back_what_it_has_before_every_commit_is_read() {
    let fixture = Fixture::empty();
    // Every commit changes every file, so each costs a read as much as it can.
    let files = |text: &str| -> Vec<(String, String)> {
        (0..24)
            .map(|file| (format!("file-{file:02}.txt"), format!("{text} {file}\n")))
            .collect()
    };
    let tree = |text: &str| {
        let files = files(text);
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect();
        fixture.tree(&files)
    };
    let (even, odd, needle) = (tree("even"), tree("odd"), tree("the needle"));
    let mut tip = Vec::new();
    for number in 0..450 {
        let tree = match number {
            3 => needle,
            _ if number % 2 == 0 => even,
            _ => odd,
        };
        let commit = fixture.commit_tree(
            &format!("Change {number}"),
            tree,
            &tip,
            Some("refs/heads/main"),
        );
        tip = vec![commit];
    }
    let search = HistorySearch::new("added:needle", NOW, 0);

    let first = search_history(
        fixture.path(),
        everything(),
        &search,
        None,
        HISTORY_SEARCH_LIMIT,
    )
    .expect("the first part");
    assert!(first.matches().is_empty());
    assert!(
        first.searched() > 0 && first.searched() < first.total(),
        "{} of {} commits in one read",
        first.searched(),
        first.total()
    );

    let (found, parts) = read(&fixture, everything(), &search);
    assert_eq!(subjects(&found), ["Change 3"]);
    assert_eq!(found[0].lines(), 24);
    assert!(parts > 1);
    let (removed, _) = read(
        &fixture,
        everything(),
        &HistorySearch::new("removed:needle path:file-07.txt", NOW, 0),
    );
    assert_eq!(subjects(&removed), ["Change 4"]);
    assert_eq!(removed[0].lines(), 1);

    let (by_message, parts) = read(
        &fixture,
        everything(),
        &HistorySearch::new("\"Change 3\"", NOW, 0),
    );
    assert_eq!(by_message.len(), 111, "3, 30 to 39 and 300 to 399");
    assert_eq!(parts, 1, "a message costs nothing to read");
}

#[test]
fn the_matches_of_a_search_shared_among_threads_keep_the_order_of_the_history() {
    let fixture = Fixture::empty();
    for number in 0..120 {
        fixture.commit(
            &format!("Step {number}"),
            &[Change::OwnedText("notes.txt", format!("step {number}\n"))],
        );
    }
    let found = matches(&fixture, "added:step");
    let numbers: Vec<String> = found
        .iter()
        .map(|found| found.entry().subject().to_owned())
        .collect();
    let newest_first: Vec<String> = (0..120)
        .rev()
        .map(|number| format!("Step {number}"))
        .collect();
    assert_eq!(numbers, newest_first);
}

#[test]
fn a_repository_without_commits_has_nothing_to_search() {
    let fixture = Fixture::empty();
    let page = search_history(
        fixture.path(),
        everything(),
        &HistorySearch::new("anything on:main", NOW, 0),
        None,
        HISTORY_SEARCH_LIMIT,
    )
    .expect("an empty search");
    assert!(page.matches().is_empty());
    assert_eq!((page.searched(), page.total()), (0, 0));
    assert_eq!(page.next(), None);
    assert_eq!(page.unknown_refs(), ["main"]);
}

#[test]
fn a_search_too_long_to_be_one_is_refused() {
    let fixture = Fixture::empty();
    let long = "a".repeat(proofread_git::MAX_QUERY_BYTES + 1);
    let refused = search_history(
        fixture.path(),
        everything(),
        &HistorySearch::new(long, NOW, 0),
        None,
        HISTORY_SEARCH_LIMIT,
    )
    .expect_err("a query past the bound");
    assert!(refused.message().contains("4096 bytes"), "{refused}");

    let mut search = HistorySearch::new("is:reviewed", NOW, 0);
    for _ in 0..=proofread_git::MAX_REVIEWS {
        search = search.reviewed("a", "b");
    }
    let refused = search_history(
        fixture.path(),
        everything(),
        &search,
        None,
        HISTORY_SEARCH_LIMIT,
    )
    .expect_err("more reviews than the bound");
    assert!(refused.message().contains("4096 reviews"), "{refused}");
}

#[test]
fn a_page_from_elsewhere_is_refused_when_it_does_not_add_up() {
    let fixture = Fixture::empty();
    for subject in ["Read one", "Write", "Read two"] {
        fixture.commit(subject, &[Change::Text("notes.txt", subject)]);
    }
    let page = search_history(
        fixture.path(),
        everything(),
        &HistorySearch::new("read", NOW, 0),
        None,
        2,
    )
    .expect("a part");
    let sent = serde_json::to_value(&page).expect("a page to send");
    let back: HistorySearchPage = serde_json::from_value(sent.clone()).expect("the same page");
    assert_eq!(back, page);
    assert_eq!(
        back.clone().with_total_at_most(1).total(),
        2,
        "never below what was asked"
    );

    let refused = |spoil: &dyn Fn(&mut serde_json::Value)| {
        let mut sent = sent.clone();
        spoil(&mut sent);
        serde_json::from_value::<HistorySearchPage>(sent)
            .expect_err("a page that does not add up")
            .to_string()
    };
    let nowhere = refused(&|page| page["matches"][0]["subject"][0]["end"] = 400.into());
    assert!(nowhere.contains("nowhere in a subject"), "{nowhere}");
    let backwards = refused(&|page| page["matches"][0]["subject"][0]["start"] = 5.into());
    assert!(backwards.contains("nowhere in a subject"), "{backwards}");
    let too_many = refused(&|page| page["searched"] = 0.into());
    assert!(too_many.contains("claims 1 matches"), "{too_many}");
    let past_the_end = refused(&|page| page["total"] = 1.into());
    assert!(past_the_end.contains("asked 2 of 1"), "{past_the_end}");
    let no_way_on = refused(&|page| page["next"] = serde_json::Value::Null);
    assert!(
        no_way_on.contains("does not say where to go on"),
        "{no_way_on}"
    );
    let no_end = refused(&|page| page["total"] = 2.into());
    assert!(no_end.contains("says where to go on"), "{no_end}");
}
