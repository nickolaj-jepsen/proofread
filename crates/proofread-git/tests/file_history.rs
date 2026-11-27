//! Following one file through the history the repository really holds.
//!
//! Every expectation is written from the fixture's own arrangement: which
//! commit changed the file, which commit renamed it, and which commit merely
//! created an unrelated file with the same name. The tests never restate the
//! adapter's algorithm, and no test reads a developer's repository.

mod support;

use proofread_git::{
    FILE_HISTORY_LIMIT, FileHistoryChangeKind, FileHistoryPath, MAX_FILE_HISTORY_LIMIT,
    read_commit, read_file_history, read_file_history_after,
};
use support::{Change, Fixture};

/// The display path a comparison row would show, as the UI passes it back.
fn follow(display: &str) -> FileHistoryPath {
    FileHistoryPath::from_display(display).expect("a display path")
}

/// The full commit ids of a page, newest first.
fn page_oids(page: &proofread_git::FileHistoryPage) -> Vec<String> {
    page.entries()
        .iter()
        .map(|entry| entry.oid().to_owned())
        .collect()
}

/// A repository whose two files have interleaved, independent histories.
fn interleaved() -> (Fixture, git2::Oid, git2::Oid, git2::Oid) {
    let fixture = Fixture::empty();
    let notes = fixture.commit("Add notes", &[Change::Text("notes.txt", "alpha\n")]);
    let view = fixture.commit(
        "Add the view",
        &[Change::Text("src/view.rs", "pub fn render() {}\n")],
    );
    let edit = fixture.commit("Edit notes", &[Change::Text("notes.txt", "beta\n")]);
    fixture.commit(
        "Edit the view",
        &[Change::Text("src/view.rs", "pub fn draw() {}\n")],
    );
    (fixture, notes, view, edit)
}

#[test]
fn only_commits_that_changed_the_file_are_listed_newest_first() {
    let (fixture, notes, view, edit) = interleaved();

    let page = read_file_history(fixture.path(), &follow("notes.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(page_oids(&page).len(), 2, "the file changed in two commits");
    assert_eq!(page.entries()[0].oid(), edit.to_string(), "newest first");
    assert_eq!(page.entries()[1].oid(), notes.to_string());
    assert!(
        page.entries()
            .iter()
            .all(|entry| entry.oid() != view.to_string()),
        "a commit that only touched another file is not part of this history"
    );
    assert_eq!(page.entries()[0].change(), FileHistoryChangeKind::Modified);
    assert_eq!(page.entries()[1].change(), FileHistoryChangeKind::Added);
    assert_eq!(page.entries()[0].path().display(), "notes.txt");
    assert!(!page.truncated(), "the whole history fits this page");
    assert_eq!(page.limit(), FILE_HISTORY_LIMIT);
}

#[test]
fn a_row_identifies_the_same_file_as_the_commit_comparison() {
    let (fixture, ..) = interleaved();

    let page = read_file_history(fixture.path(), &follow("notes.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    for entry in page.entries() {
        let review = read_commit(fixture.path(), entry.oid()).expect("the commit's own review");
        let file = review
            .comparison()
            .files()
            .iter()
            .find(|file| file.id() == entry.file())
            .unwrap_or_else(|| {
                panic!(
                    "the followed file identity must select a file in commit {}'s comparison",
                    entry.short_oid()
                )
            });
        assert_eq!(
            file.path(),
            entry.path().display(),
            "the row's path is the comparison's path"
        );
        assert_eq!(
            entry.short_oid(),
            &entry.oid().chars().take(7).collect::<String>(),
            "the short identity is derived from the full one"
        );
        assert_eq!(
            entry.comparison_id(),
            proofread_git::commit_comparison_id(entry.oid())
        );
    }
}

#[test]
fn a_path_no_commit_touched_is_an_empty_page_and_never_a_similar_name() {
    let (fixture, ..) = interleaved();

    for absent in ["notes.md", "src/notes.txt", "view.rs", "src/view.rs.bak"] {
        let page = read_file_history(fixture.path(), &follow(absent), FILE_HISTORY_LIMIT)
            .expect("an absent path is not a failure");
        assert!(page.is_empty(), "`{absent}` was never committed");
        assert!(!page.truncated());
    }
}

#[test]
fn a_deleted_file_still_has_its_history() {
    let fixture = Fixture::empty();
    let added = fixture.commit("Add draft", &[Change::Text("draft.md", "draft\n")]);
    let edited = fixture.commit("Edit draft", &[Change::Text("draft.md", "final\n")]);
    let deleted = fixture.commit("Remove draft", &[Change::Delete("draft.md")]);

    let page = read_file_history(fixture.path(), &follow("draft.md"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&page),
        [deleted.to_string(), edited.to_string(), added.to_string()],
        "the tip no longer holds the file, but its deletion is the newest change"
    );
    assert_eq!(page.entries()[0].change(), FileHistoryChangeKind::Deleted);
    assert_eq!(page.entries()[0].path().display(), "draft.md");
}

#[test]
fn a_rename_is_followed_backwards_and_shown_as_a_path_transition() {
    let fixture = Fixture::empty();
    let body = "A guide with a distinctive body that survives the move.\n";
    let added = fixture.commit("Add the guide", &[Change::Text("docs/readme.md", body)]);
    let renamed = fixture.commit(
        "Rename the guide",
        &[
            Change::Delete("docs/readme.md"),
            Change::Text("docs/guide.md", body),
        ],
    );
    let edited = fixture.commit(
        "Extend the guide",
        &[Change::OwnedText("docs/guide.md", format!("{body}More.\n"))],
    );

    let page = read_file_history(fixture.path(), &follow("docs/guide.md"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&page),
        [edited.to_string(), renamed.to_string(), added.to_string()],
        "the older history is reached under the name the file had then"
    );
    let rename = &page.entries()[1];
    assert_eq!(rename.change(), FileHistoryChangeKind::Renamed);
    assert_eq!(rename.path().display(), "docs/guide.md");
    assert_eq!(
        rename.previous_path().map(FileHistoryPath::display),
        Some("docs/readme.md")
    );
    let origin = &page.entries()[2];
    assert_eq!(origin.change(), FileHistoryChangeKind::Added);
    assert_eq!(
        origin.path().display(),
        "docs/readme.md",
        "the row before the rename names the file as it was then"
    );
    assert_eq!(
        origin.previous_path().map(FileHistoryPath::display),
        None,
        "only a real detected rename carries a previous name"
    );

    // The old name reaches the history it had, including the commit that
    // renamed it away; the newer name's commits belong to the name it has now.
    let from_old_name = read_file_history(
        fixture.path(),
        &follow("docs/readme.md"),
        FILE_HISTORY_LIMIT,
    )
    .expect("a readable file history");
    assert_eq!(
        page_oids(&from_old_name),
        [renamed.to_string(), added.to_string()],
        "the rename row is the transition out of the old name"
    );
    assert_eq!(
        from_old_name.entries()[0].change(),
        FileHistoryChangeKind::Renamed
    );
    assert_eq!(
        from_old_name.entries()[0]
            .previous_path()
            .map(FileHistoryPath::display),
        Some("docs/readme.md")
    );
}

#[test]
fn a_file_recreated_at_the_same_path_does_not_inherit_the_older_files_commits() {
    let fixture = Fixture::empty();
    let old = fixture.commit("Add old notes", &[Change::Text("notes.txt", "old\n")]);
    let removed = fixture.commit("Remove old notes", &[Change::Delete("notes.txt")]);
    let recreated = fixture.commit("Add new notes", &[Change::Text("notes.txt", "new\n")]);
    let edited = fixture.commit("Edit new notes", &[Change::Text("notes.txt", "newer\n")]);

    let page = read_file_history(fixture.path(), &follow("notes.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&page),
        [edited.to_string(), recreated.to_string()],
        "the newer file begins where it was added"
    );
    assert!(
        page.entries()
            .iter()
            .all(|entry| entry.oid() != old.to_string() && entry.oid() != removed.to_string()),
        "an older file with the same path is a different file"
    );
    assert_eq!(page.entries()[1].change(), FileHistoryChangeKind::Added);
}

#[test]
fn an_undetected_rename_is_an_addition_and_a_deletion_not_a_joined_history() {
    let fixture = Fixture::empty();
    let old = fixture.commit(
        "Add the old file",
        &[Change::OwnedText("old.txt", "a".repeat(400))],
    );
    // No shared bytes beyond the line ending, so the bounded similarity pass
    // cannot call this a rename. The adapter must report what Git reports: one
    // deletion and one addition, not one file with a joined history.
    let swapped = fixture.commit(
        "Swap the file",
        &[
            Change::Delete("old.txt"),
            Change::OwnedText("new.txt", "b".repeat(400)),
        ],
    );

    let followed = read_file_history(fixture.path(), &follow("new.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&followed),
        [swapped.to_string()],
        "the new name begins where it was added"
    );
    assert_eq!(followed.entries()[0].change(), FileHistoryChangeKind::Added);
    assert!(
        followed
            .entries()
            .iter()
            .all(|entry| entry.oid() != old.to_string()),
        "the old file's commits are not claimed for the new name"
    );

    let old_side = read_file_history(fixture.path(), &follow("old.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&old_side),
        [swapped.to_string(), old.to_string()],
        "the old name keeps its own deletion and origin"
    );
    assert_eq!(
        old_side.entries()[0].change(),
        FileHistoryChangeKind::Deleted
    );
}

#[test]
fn a_page_reports_its_limit_and_whether_more_matches_exist() {
    let fixture = Fixture::empty();
    let mut newest_first: Vec<String> = Vec::new();
    newest_first.push(
        fixture
            .commit("Start the log", &[Change::Text("log.txt", "0\n")])
            .to_string(),
    );
    for step in 1..=4 {
        newest_first.push(
            fixture
                .commit(
                    "Extend the log",
                    &[Change::OwnedText("log.txt", format!("{step}\n"))],
                )
                .to_string(),
        );
    }
    newest_first.reverse();

    let first = read_file_history(fixture.path(), &follow("log.txt"), 2).expect("a first page");
    assert_eq!(first.limit(), 2);
    assert_eq!(first.entries().len(), 2);
    assert!(first.truncated(), "three more matching commits remain");
    assert_eq!(page_oids(&first), newest_first[..2].to_vec());

    let second = read_file_history_after(
        fixture.path(),
        &follow("log.txt"),
        Some(first.entries()[1].oid()),
        2,
    )
    .expect("a second page");
    assert_eq!(second.entries().len(), 2);
    assert!(second.truncated());
    assert_eq!(page_oids(&second), newest_first[2..4].to_vec());

    let third = read_file_history_after(
        fixture.path(),
        &follow("log.txt"),
        Some(second.entries()[1].oid()),
        2,
    )
    .expect("a third page");
    assert_eq!(third.entries().len(), 1);
    assert!(!third.truncated(), "the last page is not truncated");
    assert_eq!(page_oids(&third), newest_first[4..].to_vec());

    let all: Vec<String> = first
        .entries()
        .iter()
        .chain(second.entries())
        .chain(third.entries())
        .map(|entry| entry.oid().to_owned())
        .collect();
    assert_eq!(
        all, newest_first,
        "paging neither repeats nor skips a match"
    );
}

#[test]
fn the_limit_is_clamped_and_an_unknown_cursor_is_reported() {
    let fixture = Fixture::empty();
    fixture.commit("Start the log", &[Change::Text("log.txt", "0\n")]);
    fixture.commit("Extend the log", &[Change::Text("log.txt", "1\n")]);

    let at_least_one =
        read_file_history(fixture.path(), &follow("log.txt"), 0).expect("a readable file history");
    assert_eq!(at_least_one.limit(), 1, "a zero limit still reads one row");

    let capped = read_file_history(fixture.path(), &follow("log.txt"), usize::MAX)
        .expect("a readable file history");
    assert_eq!(capped.limit(), MAX_FILE_HISTORY_LIMIT);

    let unknown = git2::Oid::ZERO_SHA1.to_string();
    let error = read_file_history_after(fixture.path(), &follow("log.txt"), Some(&unknown), 2)
        .expect_err("a cursor the walk never reaches is not silently ignored");
    assert!(
        error.message().contains("changed since this page"),
        "the message names the stale cursor: {error}"
    );
}

#[test]
fn a_merge_that_leaves_the_file_alone_is_not_a_match_but_its_side_branch_is() {
    let fixture = Fixture::empty();
    let base = fixture.commit("Base", &[Change::Text("shared.txt", "base\n")]);
    fixture
        .repository()
        .branch(
            "topic",
            &fixture
                .repository()
                .find_commit(base)
                .expect("the base commit"),
            false,
        )
        .expect("a topic branch");
    let topic = fixture.commit_on(
        "refs/heads/topic",
        "Topic edit",
        &[Change::Text("shared.txt", "topic\n")],
    );
    let main_side = fixture.commit(
        "Main edit",
        &[
            Change::Text("shared.txt", "base\n"),
            Change::Text("other.txt", "main\n"),
        ],
    );
    let merge = fixture.merge(main_side, topic, "Merge the topic");
    // Make the topic commit reachable only through the merge, so its row can
    // only come from following the lineage across the merge's second parent.
    fixture
        .repository()
        .find_reference("refs/heads/topic")
        .expect("the topic branch")
        .delete()
        .expect("delete the topic branch");

    let page = read_file_history(fixture.path(), &follow("shared.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&page),
        [topic.to_string(), base.to_string()],
        "the merge carried the file unchanged, and the side branch's own edit is reachable"
    );
    assert!(
        page.entries()
            .iter()
            .all(|entry| entry.oid() != merge.to_string() && entry.oid() != main_side.to_string()),
        "a merge or main-line commit that did not change the file is not a match"
    );
    assert_eq!(page.entries()[0].change(), FileHistoryChangeKind::Modified);
    assert_eq!(page.entries()[1].change(), FileHistoryChangeKind::Added);
}

#[test]
fn a_merge_that_resolves_the_file_itself_is_a_match() {
    let fixture = Fixture::empty();
    let base = fixture.commit("Base", &[Change::Text("shared.txt", "base\n")]);
    fixture
        .repository()
        .branch(
            "topic",
            &fixture
                .repository()
                .find_commit(base)
                .expect("the base commit"),
            false,
        )
        .expect("a topic branch");
    let topic = fixture.commit_on(
        "refs/heads/topic",
        "Topic edit",
        &[Change::Text("shared.txt", "topic\n")],
    );
    let main_side = fixture.commit(
        "Main edit",
        &[
            Change::Text("shared.txt", "base\n"),
            Change::Text("other.txt", "main\n"),
        ],
    );
    let resolved = fixture.tree(&[
        ("shared.txt", "resolved by the merge\n"),
        ("other.txt", "main\n"),
    ]);
    let merge = fixture.commit_tree(
        "Merge with a resolution",
        resolved,
        &[main_side, topic],
        Some("HEAD"),
    );

    let page = read_file_history(fixture.path(), &follow("shared.txt"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&page),
        [merge.to_string(), topic.to_string(), base.to_string()],
        "the merge's own resolution is newest, then the side branch and its base"
    );
    assert_eq!(page.entries()[0].change(), FileHistoryChangeKind::Modified);
    assert_eq!(page.entries()[1].change(), FileHistoryChangeKind::Modified);
    assert_eq!(page.entries()[2].change(), FileHistoryChangeKind::Added);
}

#[test]
fn a_mode_only_change_is_a_match_with_the_reviews_own_kind() {
    let fixture = Fixture::empty();
    let added = fixture.commit("Add the tool", &[Change::Text("tool.sh", "#!/bin/sh\n")]);
    let mode = fixture.commit("Make the tool executable", &[Change::Executable("tool.sh")]);

    let page = read_file_history(fixture.path(), &follow("tool.sh"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(page_oids(&page), [mode.to_string(), added.to_string()]);
    assert_eq!(
        page.entries()[0].change(),
        FileHistoryChangeKind::ModeChanged
    );
    assert_eq!(page.entries()[0].path().display(), "tool.sh");
}

#[test]
fn raw_path_bytes_are_the_identity_and_round_trip_through_display() {
    let weird: &[u8] = b"notes\xff.txt";
    // The literal text of the escape the adapter prints for the byte above.
    let twin: &[u8] = b"notes\\303\\277.txt";

    let fixture = Fixture::empty();
    let raw = fixture.commit("Add a raw-path file", &[Change::RawPath(weird, b"raw\n")]);
    let literal = fixture.commit("Add a literal twin", &[Change::RawPath(twin, b"twin\n")]);

    let identity = FileHistoryPath::from_raw(weird.to_vec());
    let twin_identity = FileHistoryPath::from_raw(twin.to_vec());
    assert_ne!(identity, twin_identity, "raw bytes decide identity");
    assert_ne!(
        identity.display(),
        twin_identity.display(),
        "the display forms stay distinct so two paths never look alike"
    );
    assert_eq!(
        FileHistoryPath::from_display(identity.display()),
        Some(identity.clone()),
        "the escape is reversible"
    );
    assert_eq!(
        FileHistoryPath::from_display(twin_identity.display()),
        Some(twin_identity.clone())
    );

    let raw_page = read_file_history(fixture.path(), &identity, FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(page_oids(&raw_page), [raw.to_string()]);
    assert_eq!(raw_page.entries()[0].path().raw(), weird);

    let twin_page = read_file_history(fixture.path(), &twin_identity, FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(page_oids(&twin_page), [literal.to_string()]);
    assert_eq!(twin_page.entries()[0].path().raw(), twin);
}

#[test]
fn text_that_is_not_an_escaped_display_path_is_refused() {
    for text in ["notes\\", "notes\\3", "notes\\30", "notes\\999", "notes\\q"] {
        assert_eq!(
            FileHistoryPath::from_display(text),
            None,
            "`{text}` is not a path this adapter printed"
        );
    }
    assert_eq!(
        FileHistoryPath::from_display("docs\\303\\251.txt")
            .expect("a valid octal escape")
            .display(),
        "docs\u{e9}.txt",
        "escaped UTF-8 is shown literally once it decodes"
    );
}

#[test]
fn a_file_deleted_long_before_the_tip_keeps_the_history_it_had() {
    let fixture = Fixture::empty();
    let added = fixture.commit("Add the draft", &[Change::Text("draft.md", "draft\n")]);
    let edited = fixture.commit("Edit the draft", &[Change::Text("draft.md", "final\n")]);
    let deleted = fixture.commit("Remove the draft", &[Change::Delete("draft.md")]);
    fixture.commit("Add the view", &[Change::Text("src/view.rs", "view\n")]);
    fixture.commit("Edit the view", &[Change::Text("src/view.rs", "view 2\n")]);

    let page = read_file_history(fixture.path(), &follow("draft.md"), FILE_HISTORY_LIMIT)
        .expect("a readable file history");
    assert_eq!(
        page_oids(&page),
        [deleted.to_string(), edited.to_string(), added.to_string()],
        "the name is absent from the newest commits but its old history is real"
    );
    assert_eq!(page.entries()[0].change(), FileHistoryChangeKind::Deleted);
}

#[test]
fn an_unreadable_parent_tree_ends_the_lineage_without_inventing_matches() {
    let fixture = Fixture::empty();
    let added = fixture.commit("Add the log", &[Change::Text("log.txt", "one\n")]);
    fixture.commit("Edit the log", &[Change::Text("log.txt", "two\n")]);
    // The commits stay readable, so the walk still visits them; only the older
    // tree is gone, which is what an incomplete local object store looks like.
    // The adapter cannot say what the file was called before the edit, so it
    // answers with no matches instead of claiming history it cannot read.
    fixture.remove_loose_object(
        fixture
            .repository()
            .find_commit(added)
            .expect("the added commit")
            .tree_id(),
    );

    let page = read_file_history(fixture.path(), &follow("log.txt"), FILE_HISTORY_LIMIT)
        .expect("an incomplete object store is not a failed read");
    assert!(
        page.is_empty(),
        "the edit cannot be compared with an unreadable parent, so no row claims it"
    );
    assert!(!page.truncated());
}

#[test]
fn a_followed_name_with_no_escaped_text_still_round_trips() {
    let identity = FileHistoryPath::from_display("plain/path.rs").expect("a display path");
    assert_eq!(identity.raw(), b"plain/path.rs");
    assert_eq!(identity.display(), "plain/path.rs");
    assert_eq!(
        FileHistoryPath::from_display("a\\\\b")
            .expect("an escaped backslash")
            .raw(),
        b"a\\b"
    );
    assert_eq!(
        FileHistoryPath::from_display("a\\\"b")
            .expect("an escaped quote")
            .raw(),
        b"a\"b"
    );
}
