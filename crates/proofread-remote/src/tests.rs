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

/// A repository whose one commit adds `files`, and that commit's id.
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

/// Serve `lines` after the hello, and the answers by id once the input ends.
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
        // A read this helper does not know.
        json!({"id": 1, "request": {"Format": {"path": "/"}}}),
        // A file history path whose text is not its own display form.
        json!({"id": 2, "request": {"ReadFileHistory": {
            "path": path, "file": "a\\9", "after": null, "limit": 5}}}),
        // A limit no history could fill, on a real repository.
        json!({"id": 3, "request": {"ReadHistoryAt": {
            "path": path, "target": null, "after": null, "limit": usize::MAX}}}),
        // A relative path and a path that is not UTF-8.
        json!({"id": 4, "request": {"ReadNavigation": {"path": "relative/repo"}}}),
        json!({"id": 5, "request": {"ReadNavigation": {"path": [47, 255, 0, 47]}}}),
        // A commit id that is not one, and a ref that names nothing.
        json!({"id": 6, "request": {"ReadCommitBased": {
            "path": path, "oid": "$(rm -rf /)", "base": "FirstParent"}}}),
        json!({"id": 7, "request": {"PinRevision": {"path": path, "revision": "--all"}}}),
        // A well-formed request beside them is still answered.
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

    // A line with no id cannot be answered: the connection ends, and says why.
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
        other => answer(other, CONTENT_BUDGET),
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
    // One side fits the budget; the other is left to be read when opened.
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
