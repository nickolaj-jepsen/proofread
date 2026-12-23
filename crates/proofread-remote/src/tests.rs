use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use proofread_comparison::{BranchComparisonMode, PinnedRevision};
use proofread_git::{BranchRequest, ComparisonBase};
use proofread_remote_protocol::{MAX_FRAME_BYTES, SideBlob};
use serde_json::json;
use tempfile::TempDir;

use super::*;

fn repository(files: &[(String, String)]) -> (TempDir, PathBuf, String) {
    let dir = TempDir::new().expect("a temporary repository");
    let path = dir.path().to_path_buf();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = git2::Repository::init_opts(&path, &options).expect("a new repository");
    let mut builder = repository.treebuilder(None).expect("a tree builder");
    for (name, text) in files {
        let blob = repository.blob(text.as_bytes()).expect("a blob");
        builder
            .insert(name, blob, git2::FileMode::Blob.into())
            .expect("add the file");
    }
    let tree = repository
        .find_tree(builder.write().expect("write the tree"))
        .expect("the tree");
    let author = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_700_000_000, 0),
    )
    .expect("a signature");
    let id = repository
        .commit(Some("HEAD"), &author, &author, "Begin", &tree, &[])
        .expect("commit");
    (dir, path, id.to_string())
}

fn line(message: &impl serde::Serialize) -> Vec<u8> {
    encode_frame(message).expect("within the frame bound")
}

fn exchange(lines: &[Vec<u8>]) -> (HashMap<RequestId, Answer>, io::Result<()>) {
    let mut input = line(&Hello::current());
    for request in lines {
        input.extend_from_slice(request);
    }
    let mut output = Vec::new();
    let served = serve(input.as_slice(), &mut output);
    let mut reader = output.as_slice();
    let _: Hello = read_frame(&mut reader)
        .expect("the hello reads")
        .expect("a hello");
    let mut answers = HashMap::new();
    while let Some(AnswerFrame { id, answer }) =
        read_frame(&mut reader).expect("every answer is a readable frame")
    {
        answers.insert(id, answer);
    }
    (answers, served)
}

#[test]
fn hostile_requests_are_refused_or_answered_with_a_problem_one_by_one() {
    let (_dir, path, oid) = repository(&[("notes.txt".to_owned(), "notes\n".to_owned())]);
    let path = path.to_string_lossy();
    let lines = [
        json!({"id": 1, "request": {"Format": {"path": "/"}}}),
        // A file history path whose text is not its own display form.
        json!({"id": 2, "request": {"ReadFileHistory": {
            "path": path, "file": "a\\9", "after": null, "limit": 5}}}),
        json!({"id": 3, "request": {"ReadHistoryAt": {
            "path": path, "target": null, "after": null, "limit": usize::MAX}}}),
        // A relative path and a path that is not UTF-8.
        json!({"id": 4, "request": {"ReadNavigation": {"path": "relative/repo"}}}),
        json!({"id": 5, "request": {"ReadNavigation": {"path": [47, 255, 0, 47]}}}),
        json!({"id": 6, "request": {"ReadCommitBased": {
            "path": path, "oid": "$(rm -rf /)", "base": "FirstParent"}}}),
        json!({"id": 7, "request": {"PinRevision": {"path": path, "revision": "--all"}}}),
        json!({"id": 8, "request": {"DescribeCommit": {"path": path, "oid": oid}}}),
    ]
    .map(|request| {
        let mut bytes = serde_json::to_vec(&request).expect("serializes");
        bytes.push(b'\n');
        bytes
    });
    let (answers, served) = exchange(&lines);
    served.expect("the connection ends cleanly with its input");
    assert!(
        matches!(answers[&1], Answer::Refused(_)),
        "{:?}",
        answers[&1]
    );
    assert!(
        matches!(answers[&2], Answer::Refused(_)),
        "{:?}",
        answers[&2]
    );
    let Answer::History(Ok(page)) = &answers[&3] else {
        panic!("a huge limit reads the history there is: {:?}", answers[&3]);
    };
    assert_eq!(page.entries().len(), 1);
    assert!(
        matches!(answers[&4], Answer::Navigation(Err(_))),
        "{:?}",
        answers[&4]
    );
    assert!(
        matches!(answers[&5], Answer::Navigation(Err(_))),
        "{:?}",
        answers[&5]
    );
    assert!(
        matches!(answers[&6], Answer::CommitReview(Err(_))),
        "{:?}",
        answers[&6]
    );
    assert!(
        matches!(answers[&7], Answer::Pinned(Err(_))),
        "{:?}",
        answers[&7]
    );
    assert!(
        matches!(answers[&8], Answer::Commit(Ok(_))),
        "{:?}",
        answers[&8]
    );

    let (answers, served) = exchange(&[b"not a request\n".to_vec()]);
    assert!(answers.is_empty());
    assert!(
        served.is_err(),
        "the helper stops on a line it cannot place"
    );
}

#[test]
fn a_commit_larger_than_one_frame_still_opens_with_its_later_sides_unloaded() {
    // Twenty sides of 480 KiB, each within the side bound, are over the frame
    // bound together.
    let side = format!("{}\n", "x".repeat(99)).repeat(480 * 1024 / 100);
    let files: Vec<(String, String)> = (0..20)
        .map(|index| (format!("file-{index:02}.txt"), side.clone()))
        .collect();
    assert!(files.len() * side.len() > MAX_FRAME_BYTES);
    let (_dir, path, oid) = repository(&files);
    let request = RequestFrame {
        id: 1,
        request: Request::ReadCommitBased {
            path,
            oid,
            base: ComparisonBase::FirstParent,
        },
    };
    let (answers, served) = exchange(&[line(&request)]);
    served.expect("the connection ends cleanly");
    let Answer::CommitReview(Ok(review)) = &answers[&1] else {
        panic!("the commit opens: {:?}", answers[&1]);
    };
    let files = review.comparison().files();
    assert_eq!(files.len(), 20, "every file is listed");
    let loaded = |file: &ChangedFile| {
        file.modified()
            .version()
            .is_some_and(|version| version.content().as_text().is_some())
    };
    assert!(loaded(&files[0]), "the first files keep their text");
    let unloaded = files.iter().filter(|file| !loaded(file)).count();
    assert!(unloaded > 0, "the sides past the budget are unloaded");
    assert!(
        files
            .iter()
            .skip_while(|file| loaded(file))
            .all(|file| !loaded(file)),
        "content is kept in file order"
    );
    let last = files[19]
        .modified()
        .version()
        .expect("the last file is present")
        .content();
    assert_eq!(
        (
            last.media_type(),
            last.as_unloaded().map(|side| side.size())
        ),
        (Content::TEXT_MEDIA_TYPE, Some(None)),
        "an unloaded side keeps its kind and claims no size"
    );
}

#[test]
fn a_history_request_answers_while_a_slow_branch_comparison_is_in_progress() {
    let (_dir, path, oid) = repository(&[("notes.txt".to_owned(), "notes\n".to_owned())]);
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let slow = move |request: Request| match request {
        Request::ReadBranchComparison { .. } => {
            // Held until the test has its history, or long enough to show the
            // history waited behind it.
            released
                .lock()
                .expect("the release")
                .recv_timeout(Duration::from_secs(10))
                .ok();
            Answer::Refused("released".to_owned())
        }
        other => answer(other, &Helper::new(CONTENT_BUDGET)),
    };
    let (helper_input, mut app_output) = io::pipe().expect("a pipe");
    let (app_input, helper_output) = io::pipe().expect("a pipe");
    let mut app_input = BufReader::new(app_input);
    std::thread::scope(|scope| {
        let serving =
            scope.spawn(|| serve_with(&Hello::current(), helper_input, helper_output, &slow));
        let pinned = PinnedRevision::new("main", oid.as_str());
        let branch = RequestFrame {
            id: 1,
            request: Request::ReadBranchComparison {
                path: path.clone(),
                request: BranchRequest::new(pinned.clone(), pinned, BranchComparisonMode::TipToTip),
            },
        };
        let history = RequestFrame {
            id: 2,
            request: Request::ReadHistoryAt {
                path: path.clone(),
                target: None,
                hidden_names: Vec::new(),
                hidden_prefixes: Vec::new(),
                after: None,
                limit: 10,
            },
        };
        for message in [line(&Hello::current()), line(&branch), line(&history)] {
            app_output.write_all(&message).expect("send");
        }
        let _: Hello = read_frame(&mut app_input).expect("reads").expect("hello");
        let first: AnswerFrame = read_frame(&mut app_input).expect("reads").expect("answer");
        release.send(()).ok();
        assert_eq!(first.id, 2, "the history answers first: {:?}", first.answer);
        assert!(
            matches!(first.answer, Answer::History(Ok(_))),
            "{:?}",
            first.answer
        );
        let second: AnswerFrame = read_frame(&mut app_input).expect("reads").expect("answer");
        assert_eq!(second.id, 1);
        drop(app_output);
        serving
            .join()
            .expect("the helper does not panic")
            .expect("the helper ends with its input");
    });
}

#[test]
fn an_answer_over_the_frame_bound_is_refused_for_its_request_alone() {
    let huge = Answer::Refused("x".repeat(MAX_FRAME_BYTES));
    let line = answer_line(7, huge);
    assert!(line.len() <= MAX_FRAME_BYTES);
    let frame: AnswerFrame = read_frame(&mut line.as_slice())
        .expect("the refusal is a readable frame")
        .expect("one frame");
    assert_eq!(frame.id, 7);
    let Answer::Refused(reason) = frame.answer else {
        panic!("expected a refusal, got {:?}", frame.answer);
    };
    assert!(reason.contains("larger than"), "{reason}");
}

#[test]
fn a_side_past_the_budget_is_read_by_itself_and_an_unknown_file_is_a_problem() {
    let (_dir, path, oid) = repository(&[
        ("a.txt".to_owned(), "a\n".to_owned()),
        ("b.txt".to_owned(), "b\n".to_owned()),
    ]);
    let mut input = line(&Hello::current());
    let review = SideReview::Commit {
        oid: oid.clone(),
        base: ComparisonBase::FirstParent,
    };
    let full = proofread_git::read_commit_based(&path, &oid, &ComparisonBase::FirstParent)
        .expect("the commit reads");
    let later = full.comparison().files()[1].id().clone();
    let ask = |id, file: FileId| {
        line(&RequestFrame {
            id,
            request: Request::ReadSide {
                path: path.clone(),
                review: review.clone(),
                file,
                side: ReviewSide::Modified,
                blob: None,
            },
        })
    };
    input.extend(line(&RequestFrame {
        id: 1,
        request: Request::ReadCommitBased {
            path: path.clone(),
            oid,
            base: ComparisonBase::FirstParent,
        },
    }));
    input.extend(ask(2, later.clone()));
    input.extend(ask(3, FileId::new("not-a-file")));
    let mut output = Vec::new();
    serve_with_budget(input.as_slice(), &mut output, 20).expect("served");
    let mut reader = output.as_slice();
    let _: Hello = read_frame(&mut reader).expect("hello").expect("a hello");
    let mut answers = HashMap::new();
    while let Some(AnswerFrame { id, answer }) = read_frame(&mut reader).expect("readable") {
        answers.insert(id, answer);
    }
    let Answer::CommitReview(Ok(listed)) = &answers[&1] else {
        panic!("the review opens: {:?}", answers[&1]);
    };
    let side = listed.comparison().files()[1]
        .modified()
        .version()
        .expect("present")
        .content()
        .as_unloaded()
        .expect("past the budget")
        .later()
        .expect("to be read when opened")
        .path()
        .to_owned();
    assert_eq!(side, later.as_str(), "it names the file to ask for");
    let Answer::Side(Ok(content)) = &answers[&2] else {
        panic!("the side reads: {:?}", answers[&2]);
    };
    assert_eq!(content.as_text(), Some("b\n"));
    assert!(
        matches!(answers[&3], Answer::Side(Err(_))),
        "{:?}",
        answers[&3]
    );
}

#[test]
fn a_side_named_by_its_object_is_read_alone_without_reading_the_review_again() {
    let (_dir, path, oid) = repository(&[
        ("a.txt".to_owned(), "a\n".to_owned()),
        ("b.txt".to_owned(), "b\n".to_owned()),
    ]);
    let full = proofread_git::read_commit_based(&path, &oid, &ComparisonBase::FirstParent)
        .expect("the commit reads");
    let file = &full.comparison().files()[1];
    let version = file.modified().version().expect("present");
    let blob = SideBlob {
        id: version.identity().expect("the object id").to_owned(),
        mode: version.mode().map(str::to_owned),
    };
    // The review named is one that cannot be read: only the object is.
    let request = |id, blob| {
        line(&RequestFrame {
            id,
            request: Request::ReadSide {
                path: path.clone(),
                review: SideReview::Commit {
                    oid: "0".repeat(40),
                    base: ComparisonBase::FirstParent,
                },
                file: file.id().clone(),
                side: ReviewSide::Modified,
                blob,
            },
        })
    };
    let mut input = line(&Hello::current());
    input.extend(request(1, Some(blob)));
    input.extend(request(
        2,
        Some(SideBlob {
            id: "not-an-object".to_owned(),
            mode: None,
        }),
    ));
    input.extend(request(3, None));
    let mut output = Vec::new();
    serve_with_budget(input.as_slice(), &mut output, 20).expect("served");
    let mut reader = output.as_slice();
    let _: Hello = read_frame(&mut reader).expect("hello").expect("a hello");
    let mut answers = HashMap::new();
    while let Some(AnswerFrame { id, answer }) = read_frame(&mut reader).expect("readable") {
        answers.insert(id, answer);
    }
    let Answer::Side(Ok(content)) = &answers[&1] else {
        panic!("the object reads: {:?}", answers[&1]);
    };
    assert_eq!(content.as_text(), Some("b\n"));
    assert!(
        matches!(answers[&2], Answer::Side(Err(_))),
        "{:?}",
        answers[&2]
    );
    assert!(
        matches!(answers[&3], Answer::Side(Err(_))),
        "without its object the review is read, and this one cannot be: {:?}",
        answers[&3]
    );
}

/// A repository of four commits: `First` and `Second` on `refs/heads/main`, a
/// `Side` commit on `refs/heads/side` and a `Remote` commit on
/// `refs/remotes/origin/only`, each of the last two branching from `First`.
struct Branched {
    /// Held for as long as the repository is read: dropping it removes the folder.
    _dir: TempDir,
    path: PathBuf,
    first: String,
    second: String,
    side: String,
    remote: String,
}

impl Branched {
    fn new() -> Self {
        let dir = TempDir::new().expect("a temporary repository");
        let path = dir.path().to_path_buf();
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(&path, &options).expect("a repository");
        let author = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_700_000_000, 0),
        )
        .expect("a signature");
        let commit = |subject: &str, parent: Option<git2::Oid>, update: Option<&str>| {
            let mut index = repository.index().expect("the index");
            let tree = repository
                .find_tree(index.write_tree().expect("a tree"))
                .expect("the tree");
            let parents: Vec<git2::Commit> = parent
                .iter()
                .map(|id| repository.find_commit(*id).expect("the parent"))
                .collect();
            let borrowed: Vec<&git2::Commit> = parents.iter().collect();
            repository
                .commit(update, &author, &author, subject, &tree, &borrowed)
                .expect("commit")
        };
        let first = commit("First", None, Some("refs/heads/main"));
        let second = commit("Second", Some(first), Some("refs/heads/main"));
        let side = commit("Side", Some(first), Some("refs/heads/side"));
        let remote = commit("Remote", Some(first), Some("refs/remotes/origin/only"));
        Self {
            _dir: dir,
            path,
            first: first.to_string(),
            second: second.to_string(),
            side: side.to_string(),
            remote: remote.to_string(),
        }
    }

    fn subjects(
        &self,
        id: RequestId,
        target: Option<&str>,
        hidden: (&[&str], &[&str]),
    ) -> Vec<String> {
        let request = json!({"id": id, "request": {"ReadHistoryAt": {
            "path": self.path.to_string_lossy(),
            "target": target,
            "hidden_names": hidden.0,
            "hidden_prefixes": hidden.1,
            "after": null,
            "limit": 50,
        }}});
        let mut line = serde_json::to_vec(&request).expect("serializes");
        line.push(b'\n');
        let (answers, served) = exchange(&[line]);
        served.expect("the connection ends cleanly");
        match &answers[&id] {
            Answer::History(Ok(page)) => {
                assert!(
                    page.ref_tips().len() >= 3,
                    "the refs are read whatever is hidden"
                );
                page.entries()
                    .iter()
                    .map(|entry| entry.subject().to_owned())
                    .collect()
            }
            other => panic!("a history page: {other:?}"),
        }
    }

    fn tips(&self) -> Vec<proofread_git::RefTip> {
        proofread_git::read_history_at(
            &self.path,
            HistoryScope::Visible {
                hidden: &HiddenRefs::new(),
            },
            None,
            50,
        )
        .expect("the history reads")
        .ref_tips()
        .to_vec()
    }
}

fn ask(id: RequestId, request: serde_json::Value) -> Answer {
    let mut line = serde_json::to_vec(&json!({"id": id, "request": request})).expect("serializes");
    line.push(b'\n');
    let (answers, served) = exchange(&[line]);
    served.expect("the connection ends cleanly");
    answers
        .get(&id)
        .cloned()
        .unwrap_or_else(|| panic!("an answer to {id}"))
}

#[test]
fn a_history_read_walks_the_ref_it_names_and_nothing_else() {
    let repository = Branched::new();
    assert_eq!(
        repository.subjects(1, Some("refs/heads/side"), (&[], &[])),
        ["Side", "First"]
    );
    assert_eq!(
        repository.subjects(2, Some("refs/heads/main"), (&[], &[])),
        ["Second", "First"]
    );
    let visible = repository.subjects(3, None, (&[], &[]));
    assert_eq!(visible.len(), 4, "{visible:?}");
    assert!(visible.contains(&"Remote".to_owned()), "{visible:?}");
}

#[test]
fn hidden_names_and_prefixes_are_left_out_of_the_walked_graph() {
    let repository = Branched::new();
    let by_name = repository.subjects(1, None, (&["refs/heads/side"], &[]));
    assert!(!by_name.contains(&"Side".to_owned()), "{by_name:?}");
    assert!(by_name.contains(&"Remote".to_owned()), "{by_name:?}");
    let by_prefix = repository.subjects(2, None, (&[], &["refs/remotes/origin/"]));
    assert!(!by_prefix.contains(&"Remote".to_owned()), "{by_prefix:?}");
    assert!(by_prefix.contains(&"Side".to_owned()), "{by_prefix:?}");
    assert_eq!(
        repository.subjects(3, None, (&["refs/heads/side"], &["refs/remotes/origin/"])),
        ["Second", "First"]
    );
}

#[test]
fn a_hidden_set_past_the_bound_is_a_problem_not_a_wider_graph() {
    let repository = Branched::new();
    let many: Vec<String> = (0..=MAX_HIDDEN_REFS)
        .map(|index| format!("refs/heads/hidden-{index}"))
        .collect();
    let Answer::History(Err(problem)) = ask(
        1,
        json!({"ReadHistoryAt": {
            "path": repository.path.to_string_lossy(),
            "target": null,
            "hidden_names": many,
            "hidden_prefixes": [],
            "after": null,
            "limit": 50,
        }}),
    ) else {
        panic!("a hidden set over the bound is refused");
    };
    assert!(problem.message().contains("cannot hide"), "{problem:?}");

    let Answer::History(Err(problem)) = ask(
        2,
        json!({"ReadHistoryAt": {
            "path": repository.path.to_string_lossy(),
            "target": null,
            "hidden_names": [],
            "hidden_prefixes": ["refs/heads/".to_owned() + &"x".repeat(MAX_REF_NAME_BYTES)],
            "after": null,
            "limit": 50,
        }}),
    ) else {
        panic!("an over-long ref name is refused");
    };
    assert!(problem.message().contains("longer than"), "{problem:?}");
}

#[test]
fn a_search_asks_the_commits_the_history_read_would_list() {
    let repository = Branched::new();
    let search = |id: RequestId, query: &str, target: Option<&str>, hidden: &[&str]| {
        let answer = ask(
            id,
            json!({"SearchHistory": {
                "path": repository.path.to_string_lossy(),
                "target": target,
                "hidden_names": hidden,
                "hidden_prefixes": [],
                "search": proofread_git::HistorySearch::new(query, 1_700_000_100, 0),
                "after": null,
                "limit": 50,
            }}),
        );
        let Answer::HistorySearch(page) = answer else {
            panic!("a part of a search: {answer:?}");
        };
        page
    };
    let subjects = |page: &proofread_git::HistorySearchPage| -> Vec<String> {
        let mut subjects: Vec<String> = page
            .matches()
            .iter()
            .map(|found| found.entry().subject().to_owned())
            .collect();
        subjects.sort();
        subjects
    };

    let everywhere = search(1, "s", None, &[]).expect("a search of every ref");
    assert_eq!(subjects(&everywhere), ["First", "Second", "Side"]);
    assert_eq!((everywhere.searched(), everywhere.total()), (4, 4));
    assert_eq!(everywhere.next(), None);

    let on_side = search(2, "on:side on:nowhere", None, &[]).expect("a search of one branch");
    assert_eq!(subjects(&on_side), ["First", "Side"]);
    assert_eq!(on_side.unknown_refs(), ["nowhere"]);

    let hidden = search(3, "s", None, &["refs/heads/side"]).expect("a search with a ref hidden");
    assert_eq!(subjects(&hidden), ["First", "Second"]);
    let one = search(4, "s", Some("refs/heads/side"), &[]).expect("a search of one ref");
    assert_eq!(subjects(&one), ["First", "Side"]);

    let many: Vec<String> = (0..=MAX_HIDDEN_REFS)
        .map(|index| format!("refs/heads/hidden-{index}"))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let problem = search(5, "s", None, &many).expect_err("a hidden set over the bound");
    assert!(problem.message().contains("cannot hide"), "{problem:?}");
    let long = "s".repeat(proofread_git::MAX_QUERY_BYTES + 1);
    let problem = search(6, &long, None, &[]).expect_err("a query over the bound");
    assert!(problem.message().contains("at most"), "{problem:?}");
}

#[test]
fn files_are_counted_for_each_commit_asked_for() {
    let repository = Branched::new();
    let answer = ask(
        1,
        json!({"CountFiles": {
            "path": repository.path.to_string_lossy(),
            "commits": [repository.second, "not-an-id"],
        }}),
    );
    let Answer::FileCounts(Ok(counts)) = answer else {
        panic!("the counts: {answer:?}");
    };
    assert!(counts[0].is_some(), "{counts:?}");
    assert_eq!(counts[1], None, "a commit that cannot be read has no count");
}

#[test]
fn new_since_counts_what_the_tip_gained_and_calls_a_rewrite_a_rewrite() {
    let repository = Branched::new();
    let ask_since = |id, was: &str, tip: &str| {
        ask(
            id,
            json!({"NewSince": {
                "path": repository.path.to_string_lossy(), "was": was, "tip": tip,
            }}),
        )
    };
    let Answer::NewSince(Ok(newer)) = ask_since(1, &repository.first, &repository.second) else {
        panic!("a count");
    };
    assert_eq!(newer.count(), 1);
    assert!(!newer.rewritten());
    let Answer::NewSince(Ok(same)) = ask_since(2, &repository.second, &repository.second) else {
        panic!("a count");
    };
    assert_eq!((same.count(), same.rewritten()), (0, false));
    let Answer::NewSince(Ok(rebased)) = ask_since(3, &repository.side, &repository.second) else {
        panic!("a count");
    };
    assert!(rebased.rewritten(), "{rebased:?}");
    let Answer::NewSince(Ok(remote)) = ask_since(4, &repository.remote, &repository.second) else {
        panic!("a count");
    };
    assert!(remote.rewritten(), "the remote line is no ancestor either");
    assert!(
        matches!(
            ask_since(5, "not-an-id", &repository.second),
            Answer::NewSince(Err(_))
        ),
        "a ref that is not a commit id is a problem"
    );
}

#[test]
fn a_commit_holding_names_the_branches_that_hold_the_commit() {
    let repository = Branched::new();
    let tips = repository.tips();
    let main = tips
        .iter()
        .find(|tip| tip.name() == "refs/heads/main")
        .expect("the main branch");
    let request = |commit: &str| {
        json!({"CommitHolding": {
            "path": repository.path.to_string_lossy(),
            "commit": commit,
            "branches": tips,
            "default": main,
        }})
    };
    let Answer::CommitHolding(Ok(holding)) = ask(1, request(&repository.second)) else {
        panic!("a holding");
    };
    assert_eq!(holding.first_parent(), Some(repository.first.as_str()));
    assert!(holding.on_default(), "{holding:?}");
    let holders: Vec<&str> = holding
        .holders()
        .iter()
        .map(|holder| holder.name())
        .collect();
    assert_eq!(holders, ["refs/heads/main"]);
    assert_eq!(holding.holders()[0].to_tip(), Some(1));
    assert_eq!(
        holding.holders()[0].whole(),
        None,
        "the default branch has no fork to count from"
    );
    assert!(
        matches!(
            ask(2, request("0123456789012345678901234567890123456789")),
            Answer::CommitHolding(Err(_))
        ),
        "a commit this repository does not have is a problem"
    );

    let many: Vec<proofread_git::RefTip> = (0..=MAX_HOLDING_BRANCHES)
        .map(|index| {
            serde_json::from_value(json!({
                "name": format!("refs/heads/branch-{index}"),
                "kind": "LocalBranch",
                "oid": repository.first,
            }))
            .expect("a branch tip")
        })
        .collect();
    let Answer::CommitHolding(Err(problem)) = ask(
        3,
        json!({"CommitHolding": {
            "path": repository.path.to_string_lossy(),
            "commit": repository.second,
            "branches": many,
            "default": null,
        }}),
    ) else {
        panic!("a branch list over the bound is refused");
    };
    assert!(problem.message().contains("at most"), "{problem:?}");
}

#[test]
fn commits_between_counts_only_the_tip_own_commits() {
    let repository = Branched::new();
    let count = |id, base: &str, tip: &str| {
        ask(
            id,
            json!({"CommitsBetween": {
                "path": repository.path.to_string_lossy(), "base": base, "tip": tip,
            }}),
        )
    };
    assert!(matches!(
        count(1, &repository.first, &repository.second),
        Answer::CommitsBetween(Ok(1))
    ));
    assert!(matches!(
        count(2, &repository.second, &repository.second),
        Answer::CommitsBetween(Ok(0))
    ));
    assert!(
        matches!(
            count(3, "not-an-id", &repository.second),
            Answer::CommitsBetween(Err(_))
        ),
        "a ref that is not a commit id is a problem"
    );
}

#[test]
fn fetch_updates_remote_tracking_refs_and_refuses_hostile_names() {
    use proofread_git::FetchOutcome;

    let remote_dir = TempDir::new().expect("a bare remote");
    let bare = git2::Repository::init_bare(remote_dir.path()).expect("init bare");
    let author = git2::Signature::new(
        "Ada Lovelace",
        "ada@example.com",
        &git2::Time::new(1_700_000_000, 0),
    )
    .expect("signature");
    let commit = |message: &str, content: &str, parents: &[&git2::Commit<'_>]| {
        let blob = bare.blob(content.as_bytes()).expect("blob");
        let mut builder = bare.treebuilder(None).expect("tree builder");
        builder
            .insert("notes.txt", blob, git2::FileMode::Blob.into())
            .expect("insert");
        let tree = bare
            .find_tree(builder.write().expect("write tree"))
            .expect("tree");
        bare.commit(
            Some("refs/heads/main"),
            &author,
            &author,
            message,
            &tree,
            parents,
        )
        .expect("commit")
    };
    let first = commit("First", "one\n", &[]);
    bare.set_head("refs/heads/main").expect("set head");

    let work_dir = TempDir::new().expect("work dir");
    let clone_path = work_dir.path().join("repo");
    let url = format!("file://{}", remote_dir.path().display());
    let cloned = std::process::Command::new("git")
        .args(["clone", &url])
        .arg(&clone_path)
        .status()
        .expect("git clone");
    assert!(cloned.success());

    let first_commit = bare.find_commit(first).expect("first commit");
    let second = commit("Second", "two\n", &[&first_commit]);

    let Answer::Fetch(outcome) = ask(
        1,
        json!({"Fetch": {"path": clone_path.to_string_lossy(), "remote": null}}),
    ) else {
        panic!("expected Fetch answer");
    };
    let FetchOutcome::Fetched(summary) = outcome else {
        panic!("expected fetched outcome: {outcome:?}");
    };
    assert_eq!(summary.updated(), 1);
    let local = git2::Repository::open(&clone_path).expect("open clone");
    assert_eq!(
        local
            .find_reference("refs/remotes/origin/main")
            .expect("origin/main")
            .target(),
        Some(second)
    );

    let Answer::Fetch(refused_flag) = ask(
        2,
        json!({"Fetch": {"path": clone_path.to_string_lossy(), "remote": "--upload-pack=sh"}}),
    ) else {
        panic!("expected Fetch answer");
    };
    assert!(matches!(refused_flag, FetchOutcome::Refused { .. }));

    let too_long = "a".repeat(MAX_REF_NAME_BYTES + 1);
    let Answer::Fetch(refused_len) = ask(
        3,
        json!({"Fetch": {"path": clone_path.to_string_lossy(), "remote": too_long}}),
    ) else {
        panic!("expected Fetch answer");
    };
    assert!(matches!(refused_len, FetchOutcome::Refused { .. }));
}

fn asked(path: &std::path::Path, change: impl FnOnce(&mut serde_json::Value)) -> Answer {
    let mut request = json!({"AskLanguage": {"path": path, "ask": {
        "tree": {"repository": "r", "id": "0123456789abcdef0123456789abcdef01234567"},
        "question": {"Uses": {"path": "notes.rs", "line": 1, "column": 0}},
        "checkout": path,
        "programs": {"Rust": path.join("notes.txt"), "Go": "/nowhere/gopls"},
        "isolation": "Required",
    }}});
    change(&mut request["AskLanguage"]["ask"]);
    let mut input = line(&Hello::current());
    input.extend(line(&json!({"id": 1, "request": request})));
    let languages = Languages::answered_by(
        |ask| {
            let programs: Vec<_> = ask.programs.keys().map(|it| it.token()).collect();
            Progress::Failed(proofread_language::Failure::Other(programs.join(" ")))
        },
        |_| Err("It is outside.".to_owned()),
    );
    let mut output = Vec::new();
    serve_with_languages(input.as_slice(), &mut output, languages).expect("a clean end");
    let mut output = output.as_slice();
    let _: Hello = read_frame(&mut output).expect("reads").expect("a hello");
    let answer: AnswerFrame = read_frame(&mut output).expect("reads").expect("an answer");
    answer.answer
}

#[test]
fn a_program_chosen_elsewhere_is_only_used_where_it_is_too() {
    let (_dir, path, _) = repository(&[]);
    std::fs::write(path.join("notes.txt"), "").expect("a file");
    let Answer::Language(Ok(Progress::Failed(failure))) = asked(&path, |_| {}) else {
        panic!("a failure");
    };
    let only = proofread_language::Failure::Other("rust".to_owned());
    assert_eq!(failure, only);
}

#[test]
fn a_question_that_leads_out_of_the_revision_is_a_problem() {
    let (_dir, path, _) = repository(&[]);
    for (field, value) in [
        ("tree", json!({"repository": "r", "id": "main"})),
        ("tree", json!({"repository": "r", "id": "--exec=x"})),
        ("checkout", json!("relative")),
        ("programs", json!({"Rust": "rust-analyzer"})),
        (
            "question",
            json!({"Uses": {"path": "/etc/a.rs", "line": 1, "column": 0}}),
        ),
        (
            "question",
            json!({"Definition": {"path": "../a.rs", "line": 1, "column": 0}}),
        ),
    ] {
        let answer = asked(&path, |ask| ask[field] = value.clone());
        assert!(
            matches!(answer, Answer::Language(Err(_))),
            "{value}: {answer:?}"
        );
    }
    let answer = asked(&path, |ask| ask["question"] = json!("Everything"));
    assert!(matches!(answer, Answer::Refused(_)), "{answer:?}");
}

#[test]
fn a_file_of_a_tree_is_read_as_text_and_never_from_the_disk() {
    let long = "x".repeat(MAX_SOURCE_BYTES + 1);
    let (_dir, path, oid) = repository(&[
        ("notes.txt".to_owned(), "notes\n".to_owned()),
        ("long.txt".to_owned(), long),
    ]);
    std::fs::write(path.join("secret.txt"), "secret").expect("a file");
    let tree = proofread_git::tree_of(&path, &oid)
        .expect("the commit reads")
        .expect("a tree");
    let read = |tree: &str, file: &str| {
        let request = json!({"ReadTreeFile": {"path": path, "tree": tree, "file": file}});
        match ask(1, request) {
            Answer::SourceText(text) => text.map_err(|problem| problem.message().to_owned()),
            other => panic!("a text: {other:?}"),
        }
    };
    assert_eq!(read(&tree, "notes.txt"), Ok("notes\n".to_owned()));
    for file in ["secret.txt", "/etc/passwd", "../notes.txt", "", "long.txt"] {
        assert!(read(&tree, file).is_err(), "{file}");
    }
    assert!(read("HEAD", "notes.txt").is_err());
}

#[test]
fn stopping_what_never_ran_starts_nothing() {
    let answer = ask(1, json!({"StopLanguages": {"repository": "r"}}));
    assert_eq!(answer, Answer::LanguagesStopped);
}

// The helper runs on a Unix host, whose paths Windows does not take for absolute.
#[cfg(unix)]
#[test]
fn the_cache_is_where_the_host_has_its_caches() {
    let folder = |variables: &[(&str, &str)]| {
        cache_folder(|name| {
            let found = variables.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| PathBuf::from(value))
        })
    };
    let home = ("HOME", "/home/ada");
    let expected = |path: &str| Some(PathBuf::from(path));
    assert_eq!(folder(&[home]), expected("/home/ada/.cache/proofread"));
    let caches = |path| [home, ("XDG_CACHE_HOME", path)];
    assert_eq!(folder(&caches("/caches")), expected("/caches/proofread"));
    assert_eq!(
        folder(&caches("caches")),
        expected("/home/ada/.cache/proofread")
    );
    assert_eq!(folder(&[("HOME", "")]), None);
}
