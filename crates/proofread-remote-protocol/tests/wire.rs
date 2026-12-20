use std::path::PathBuf;

use proofread_comparison::{
    BranchCommit, BranchComparison, BranchComparisonMode, ChangedFile, Comparison, ComparisonId,
    Content, FileId, FileSide, MAX_ARTIFACT_SIDE_BYTES, MAX_TEXT_SIDE_BYTES, PinnedRevision,
    ReadLater, SideFacts, Snapshot, SnapshotId,
};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    ComparisonParent, FileHistoryPage, FileHistoryPath, HistoryPage, HistorySearch,
    HistorySearchPage, NavigationCatalog, Nearby, NewSince, Problem, RefTip, RemoteAddress,
    RepositoryOpen,
};
use proofread_language::{
    Answer as Named, Ask, Definition, Failure, Found, Isolation, Language, MAX_SOURCE_BYTES, Place,
    Progress, Question, Source, Stage, Tree,
};
use proofread_remote_protocol::{
    Answer, AnswerFrame, FrameError, FrameId, MAX_FRAME_BYTES, Request, RequestFrame, ReviewSide,
    SideBlob, SideReview, encode_frame, read_frame, write_frame,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const PARENT: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn value<T: DeserializeOwned>(json: Value) -> T {
    serde_json::from_value(json).expect("a well-formed value reads")
}

fn answer_trips(answer: Answer) {
    let frame = AnswerFrame { id: 3, answer };
    let line = encode_frame(&frame).expect("within the frame bound");
    let read: AnswerFrame = read_frame(&mut line.as_slice())
        .expect("the frame reads")
        .expect("one frame");
    assert_eq!(read, frame);
}

fn request_trips(request: Request) {
    let frame = RequestFrame { id: 4, request };
    let line = encode_frame(&frame).expect("within the frame bound");
    let read: RequestFrame = read_frame(&mut line.as_slice())
        .expect("the frame reads")
        .expect("one frame");
    assert_eq!(read, frame);
}

fn answer_is_refused(answer: Answer, spoil: impl FnOnce(&mut Value)) -> String {
    let mut frame = serde_json::to_value(AnswerFrame { id: 11, answer }).expect("serializes");
    spoil(&mut frame);
    let line = serde_json::to_vec(&frame).expect("serializes");
    refused_line(line)
}

fn refused_line(mut line: Vec<u8>) -> String {
    line.push(b'\n');
    let error = match read_frame::<AnswerFrame>(&mut line.as_slice()) {
        Err(FrameError::Malformed(error)) => error.to_string(),
        other => panic!("expected a malformed frame, got {other:?}"),
    };
    let FrameId { id } = serde_json::from_slice(&line).expect("the id still reads");
    assert_eq!(id, 11);
    error
}

fn comparison() -> Comparison {
    let bytes: Vec<u8> = (0..=255).collect();
    Comparison::new(
        ComparisonId::new(format!("git/{OID}")),
        Snapshot::new(SnapshotId::new(PARENT), "8abcdef"),
        Snapshot::new(SnapshotId::new(OID), "0123456"),
        [
            ChangedFile::new(
                FileId::new("src/lib.rs"),
                FileSide::present_with(
                    "src/lib.rs",
                    Content::text("fn a() {}\n\"quoted\" \u{e9}\n"),
                    SideFacts::new().with_identity("aaaa").with_mode("100644"),
                ),
                FileSide::present_with(
                    "src/lib.rs",
                    Content::text("fn b() {}\n"),
                    SideFacts::new().with_identity("bbbb").with_mode("100755"),
                ),
            ),
            ChangedFile::new(
                FileId::new("model.bin"),
                FileSide::Missing,
                FileSide::present(
                    "model.bin",
                    Content::artifact("application/octet-stream", "bytes/v1", bytes),
                ),
            ),
            ChangedFile::new(
                FileId::new("big.txt"),
                FileSide::present("old/big.txt", Content::unloaded("text/plain", "text", 9)),
                FileSide::present(
                    "big.txt",
                    Content::unloaded_to_read_later(ReadLater::new(
                        "big.txt",
                        Some("text/plain".into()),
                    )),
                ),
            ),
            ChangedFile::new(
                FileId::new("gone.txt"),
                FileSide::present(
                    "gone.txt",
                    Content::unloaded_unknown_size("text/plain", "text"),
                ),
                FileSide::Missing,
            ),
        ],
    )
    .with_files_note("The list may be cut off.")
}

fn branch(mode: BranchComparisonMode) -> BranchComparison {
    BranchComparison::new(
        PinnedRevision::new("main", PARENT),
        PinnedRevision::new("topic", OID),
        Some(PARENT.to_owned()),
        mode,
        comparison(),
    )
    .expect("a merge base is named")
    .with_commits(
        vec![
            BranchCommit::new(OID, "Add b", "Ada", 1)
                .with_authored_at("1970-01-01 00:00")
                .with_parents(vec![OID.to_owned()]),
        ],
        true,
    )
}

fn parent_json() -> Value {
    json!({"oid": PARENT, "short_oid": "spoofed", "position": 2, "count": 2})
}

fn main_tip() -> RefTip {
    value(json!({"name": "refs/heads/main", "kind": "LocalBranch", "oid": OID}))
}

fn holding_json() -> Value {
    json!({
        "first_parent": PARENT,
        "on_default": true,
        "holders": [{
            "name": "refs/heads/main", "merge_base": PARENT,
            "to_tip": 2, "up_to_here": 3, "whole": null,
        }],
    })
}

fn description_json() -> Value {
    json!({
        "commit": format!("git/{OID}"),
        "metadata": {
            "id": OID, "short_id": "0123456", "author": "Ada",
            "authored_at": "2026-12-10 23:00 +0100", "authored_seconds": 1_765_400_000,
            "subject": "Add b", "body": "Body.\n"
        },
        "parents": [parent_json()],
    })
}

fn file_history_json(changes: Value) -> Value {
    json!({
        "entries": [{
            "oid": OID, "short_oid": "spoofed", "subject": "Move it", "author": "Ada",
            "authored_at": "2026-12-10 23:00 +0100", "changes": changes,
        }],
        "truncated": true,
        "limit": 50,
    })
}

fn renamed_change() -> Value {
    json!([{"kind": "Renamed", "previous": "old \\\"name\\\".rs", "path": "new.rs", "file": "new.rs"}])
}

#[test]
fn a_comparison_and_every_read_result_cross_unchanged() {
    answer_trips(Answer::Branch(Ok(branch(BranchComparisonMode::MergeBase))));
    answer_trips(Answer::Branch(Ok(branch(BranchComparisonMode::TipToTip))));
    answer_trips(Answer::Branch(Err(value::<Problem>(json!(
        "no such branch"
    )))));

    let parent: ComparisonParent = value(parent_json());
    assert_eq!(
        parent.short_oid(),
        "89abcde",
        "the short id is derived again"
    );
    let description: CommitDescription = value(description_json());
    answer_trips(Answer::Commit(Ok(description.clone())));
    let review: CommitReview = value(json!({
        "description": description_json(),
        "baseline": parent_json(),
        "comparison": serde_json::to_value(comparison()).expect("serializes"),
    }));
    assert_eq!(review.comparison(), &comparison());
    answer_trips(Answer::CommitReview(Ok(review)));

    let catalog: NavigationCatalog = value(json!({
        "worktrees": [{
            "path": "/srv/repo", "name": "repo", "head": {"Branch": {"name": "main"}},
            "problem": null, "is_main": true
        }, {
            "path": [47, 116, 255], "name": "t", "head": null,
            "problem": "It is locked.", "is_main": false
        }],
        "refs": [{"name": "refs/heads/main", "kind": "LocalBranch", "oid": OID}],
        "tags": [{"name": "refs/tags/v1.0", "kind": "Tag", "oid": OID}],
        "default_branch": "main",
        "branch_activity": [{
            "tip": {"name": "refs/heads/main", "kind": "LocalBranch", "oid": OID},
            "committed_seconds": 1_765_400_000, "ahead": 3
        }],
        "problem": null,
    }));
    assert_eq!(catalog.worktrees().len(), 2);
    assert_eq!(catalog.tags()[0].name(), "refs/tags/v1.0");
    answer_trips(Answer::Navigation(Ok(catalog)));

    let tips: BranchTips =
        value(json!({"base": "Same", "head": {"Moved": {"to": OID, "new_commits": 2}}}));
    answer_trips(Answer::Tips(Ok(tips)));
    answer_trips(Answer::Tips(Ok(value(
        json!({"base": "Gone", "head": {"Moved": {"to": OID, "new_commits": null}}}),
    ))));

    let history: FileHistoryPage = value(file_history_json(renamed_change()));
    let entry = &history.entries()[0];
    assert_eq!(
        entry.short_oid(),
        "0123456",
        "the short id is derived again"
    );
    assert_eq!(
        entry.previous_path().map(FileHistoryPath::raw),
        Some(&b"old \"name\".rs"[..])
    );
    answer_trips(Answer::FileHistory(Ok(history)));

    let elsewhere = odd_path(b"/srv/\xff");
    let nearby: Nearby = value(json!({"Holds": [
        {"name": "a", "path": "/srv/a"},
        {"name": "b", "path": serde_json::to_value(b"/srv/\xff").expect("bytes")},
    ]}));
    let Nearby::Holds(repositories) = &nearby else {
        panic!("expected the repositories a folder holds");
    };
    assert_eq!(repositories[1].path(), elsewhere);
    answer_trips(Answer::Nearby(Some(nearby)));
    answer_trips(Answer::Nearby(Some(value(
        json!({"Inside": {"name": "a", "path": "/srv/a"}}),
    ))));
    answer_trips(Answer::Nearby(None));

    answer_trips(Answer::Remotes(vec![value::<RemoteAddress>(
        json!({"name": "origin", "url": "https://github.com/o/r.git"}),
    )]));
    answer_trips(Answer::Pinned(Ok(PinnedRevision::new("main", OID))));

    let new_since: NewSince = value(json!({"count": 2, "rewritten": false}));
    assert_eq!((new_since.count(), new_since.rewritten()), (2, false));
    answer_trips(Answer::NewSince(Ok(new_since)));
    answer_trips(Answer::NewSince(Err(Problem::new("unknown commit"))));

    let holding: CommitHolding = value(holding_json());
    assert_eq!(holding.first_parent(), Some(PARENT));
    assert!(holding.on_default());
    assert_eq!(holding.holders()[0].to_tip(), Some(2));
    assert_eq!(holding.holders()[0].whole(), None);
    answer_trips(Answer::CommitHolding(Ok(holding)));
    answer_trips(Answer::CommitHolding(Err(Problem::new(
        "not a commit here",
    ))));

    answer_trips(Answer::CommitsBetween(Ok(3)));
    answer_trips(Answer::CommitsBetween(Err(Problem::new("no commits"))));

    let page: HistoryPage = value(json!({
        "entries": [], "has_more": true, "total": 4, "ref_tips": [
            {"name": "refs/heads/main", "kind": "LocalBranch", "oid": OID}
        ],
    }));
    assert_eq!(page.ref_tips()[0].name(), "refs/heads/main");
    answer_trips(Answer::History(Ok(page)));
}

#[test]
fn every_request_crosses_unchanged() {
    let path = odd_path(b"/srv/repo; $(touch x) '\"\\\xff");
    request_trips(Request::Nearby { path: path.clone() });
    request_trips(Request::ReadNavigation { path: path.clone() });
    request_trips(Request::DescribeCommit {
        path: path.clone(),
        oid: OID.to_owned(),
    });
    for base in [
        ComparisonBase::FirstParent,
        ComparisonBase::Parent(value(parent_json())),
    ] {
        request_trips(Request::ReadCommitBased {
            path: path.clone(),
            oid: OID.to_owned(),
            base,
        });
    }
    request_trips(Request::ReadFileHistory {
        path: path.clone(),
        file: FileHistoryPath::from_raw(b"dir/\xff\\ \"x\".rs".to_vec()),
        after: Some(OID.to_owned()),
        limit: 50,
    });
    request_trips(Request::PinRevision {
        path: path.clone(),
        revision: "origin/main".to_owned(),
    });
    request_trips(Request::CheckBranchTips {
        path: path.clone(),
        base: PinnedRevision::new("main", PARENT),
        head: PinnedRevision::new("topic", OID),
    });
    request_trips(Request::ReadBranchComparison {
        path: path.clone(),
        request: BranchRequest::new(
            PinnedRevision::new("main", PARENT),
            PinnedRevision::new("topic", OID),
            BranchComparisonMode::TipToTip,
        ),
    });
    request_trips(Request::ReadRemotes { path: path.clone() });
    request_trips(Request::ReadHistoryAt {
        path: path.clone(),
        target: None,
        hidden_names: vec!["refs/heads/main".to_owned()],
        hidden_prefixes: vec!["refs/remotes/origin/".to_owned()],
        after: Some(OID.to_owned()),
        limit: 50,
    });
    request_trips(Request::ReadHistoryAt {
        path: path.clone(),
        target: Some("refs/heads/main".to_owned()),
        hidden_names: Vec::new(),
        hidden_prefixes: Vec::new(),
        after: None,
        limit: 50,
    });
    request_trips(Request::SearchHistory {
        path: path.clone(),
        target: None,
        hidden_names: vec!["refs/heads/main".to_owned()],
        hidden_prefixes: vec!["refs/remotes/origin/".to_owned()],
        search: HistorySearch::new("added:unwrap on:main", 1_765_400_000, 3600)
            .reviewed(PARENT, OID),
        after: Some(OID.to_owned()),
        limit: 1000,
    });
    request_trips(Request::CountFiles {
        path: path.clone(),
        commits: vec![OID.to_owned(), PARENT.to_owned()],
    });
    request_trips(Request::NewSince {
        path: path.clone(),
        was: PARENT.to_owned(),
        tip: OID.to_owned(),
    });
    request_trips(Request::CommitHolding {
        path: path.clone(),
        commit: OID.to_owned(),
        branches: vec![main_tip()],
        default: Some(main_tip()),
    });
    request_trips(Request::CommitsBetween {
        path: path.clone(),
        base: PARENT.to_owned(),
        tip: OID.to_owned(),
    });
    for (review, side) in [
        (
            SideReview::Commit {
                oid: OID.to_owned(),
                base: ComparisonBase::FirstParent,
            },
            ReviewSide::Original,
        ),
        (
            SideReview::Branch {
                request: BranchRequest::new(
                    PinnedRevision::new("main", PARENT),
                    PinnedRevision::new("topic", OID),
                    BranchComparisonMode::MergeBase,
                ),
            },
            ReviewSide::Modified,
        ),
    ] {
        request_trips(Request::ReadSide {
            path: path.clone(),
            review: review.clone(),
            file: FileId::new("src/a \"b\".rs"),
            side,
            blob: None,
        });
        request_trips(Request::ReadSide {
            path: path.clone(),
            review,
            file: FileId::new("src/a \"b\".rs"),
            side,
            blob: Some(SideBlob {
                id: OID.to_owned(),
                mode: Some("100644".to_owned()),
            }),
        });
    }
}

#[test]
fn a_side_answer_crosses_unchanged_and_one_over_the_bound_is_refused() {
    answer_trips(Answer::Side(Ok(Content::text("text\n"))));
    answer_trips(Answer::Side(Err(Problem::new(
        "That file is not in the review.",
    ))));
    let over = "x".repeat(MAX_TEXT_SIDE_BYTES + 1);
    let error = answer_is_refused(Answer::Side(Ok(Content::text("x"))), |frame| {
        frame["answer"]["Side"]["Ok"]["Text"] = json!(over);
    });
    assert!(!error.is_empty(), "a side over the bound is refused");
}

#[test]
fn what_is_asked_of_a_name_and_answered_crosses_unchanged() {
    let place = Place {
        path: "src/\u{e9} \"b\".rs".to_owned(),
        line: 3,
        column: 9,
    };
    let path = odd_path(b"/srv/not\xffutf8");
    for question in [
        Question::Definition(place.clone()),
        Question::Uses(place.clone()),
    ] {
        request_trips(Request::AskLanguage {
            path: path.clone(),
            ask: Ask {
                tree: Tree {
                    repository: "ssh://dev/srv/app/.git".to_owned(),
                    id: OID.to_owned(),
                },
                question,
                checkout: Some("/srv/app".into()),
                programs: Language::ALL
                    .map(|language| (language, format!("/opt/{}", language.token()).into()))
                    .into(),
                isolation: Isolation::Required,
                first: vec!["src/b.rs".to_owned()],
            },
        });
    }
    let outside = Source::Outside {
        label: "std/src/path.rs".to_owned(),
        path: "/lib/std/src/path.rs".into(),
    };
    request_trips(Request::ReadTreeFile {
        path,
        tree: OID.to_owned(),
        file: place.path.clone(),
    });
    request_trips(Request::ReadOutside {
        source: outside.clone(),
    });
    request_trips(Request::StopLanguages {
        repository: "ssh://dev/srv/app/.git".to_owned(),
    });

    let found = |source: Source| Found {
        source,
        line: 3,
        name: 3..5,
        text: "fn \u{e9}() {}".to_owned(),
        is_test: true,
    };
    let definition = Definition {
        found: found(outside),
        first_line: 2,
        excerpt: vec!["/// It is.".to_owned(), "fn \u{e9}() {}".to_owned()],
    };
    let uses = Named::Uses {
        uses: vec![found(Source::Tree(place.path))],
        left_out: 7,
    };
    let done = |answer| Progress::Done {
        answer,
        notes: vec!["Something may be missing.".to_owned()],
    };
    for progress in [
        Progress::Working(Stage::WritingFiles),
        Progress::Working(Stage::Indexing(Some(40))),
        Progress::Failed(Failure::NoSandbox),
        Progress::Failed(Failure::NoServer {
            language: Language::Go,
            sought: "gopls".to_owned(),
        }),
        done(Named::Definitions(vec![definition])),
        done(uses),
    ] {
        answer_trips(Answer::Language(Ok(progress)));
    }
    answer_trips(Answer::Language(Err(Problem::new("No."))));
    answer_trips(Answer::LanguagesStopped);
}

#[test]
fn the_longest_answers_about_names_fit_one_frame() {
    // Six bytes each once they are escaped.
    let text = |bytes| "\u{1}".repeat(bytes);
    answer_trips(Answer::SourceText(Ok(text(MAX_SOURCE_BYTES))));
    let found = Found {
        source: Source::Outside {
            label: text(200),
            path: format!("/{}", "x".repeat(4000)).into(),
        },
        line: 1_000_000,
        name: 0..400,
        text: text(400),
        is_test: true,
    };
    answer_trips(Answer::Language(Ok(Progress::Done {
        answer: Named::Uses {
            uses: vec![found; 500],
            left_out: usize::MAX,
        },
        notes: vec![text(1000); 10],
    })));
}

fn search_page_json() -> Value {
    json!({
        "matches": [{
            "entry": {
                "oid": OID, "subject": "Add b", "author": "Ada",
                "authored_at": "2026-12-10 23:00 +0100", "authored_seconds": 1_765_400_000,
                "parents": [PARENT], "refs": []
            },
            "subject": [{"start": 0, "end": 3}],
            "lines": 2
        }],
        "searched": 40, "total": 90, "next": OID, "unknown_refs": ["gone"], "unread": 1,
    })
}

#[test]
fn a_part_of_a_search_crosses_unchanged() {
    let page: HistorySearchPage = value(search_page_json());
    assert_eq!(page.matches()[0].subject().first(), Some(&(0..3)));
    assert_eq!(page.matches()[0].lines(), 2);
    assert_eq!((page.searched(), page.total()), (40, 90));
    assert_eq!(page.next(), Some(OID));
    assert_eq!(page.unknown_refs(), ["gone"]);
    assert_eq!(page.unread(), 1);
    answer_trips(Answer::HistorySearch(Ok(page)));
    answer_trips(Answer::HistorySearch(Err(Problem::new("no such ref"))));
}

#[test]
fn a_part_of_a_search_that_does_not_add_up_is_refused() {
    let refused = |spoil: &dyn Fn(&mut Value)| {
        answer_is_refused(
            Answer::HistorySearch(Ok(value(search_page_json()))),
            |frame| spoil(&mut frame["answer"]["HistorySearch"]["Ok"]),
        )
    };
    let nowhere = refused(&|page| page["matches"][0]["subject"][0]["end"] = json!(6));
    assert!(nowhere.contains("nowhere in a subject"), "{nowhere}");
    let too_far = refused(&|page| page["searched"] = json!(91));
    assert!(too_far.contains("asked 91 of 90"), "{too_far}");
    let no_end = refused(&|page| page["searched"] = json!(90));
    assert!(no_end.contains("says where to go on"), "{no_end}");
}

#[test]
fn a_history_entry_derives_its_short_id_again() {
    let page: HistoryPage = value(json!({
        "entries": [{
            "oid": OID, "short_oid": "spoofed", "subject": "Add b", "author": "Ada",
            "authored_at": "2026-12-10 23:00 +0100", "authored_seconds": 1_765_400_000,
            "parents": [PARENT], "refs": []
        }],
        "has_more": false, "total": 1, "ref_tips": [],
    }));
    assert_eq!(page.entries()[0].short_oid(), "0123456");
}

#[test]
fn a_history_page_counting_fewer_commits_than_it_carries_is_refused() {
    let entry = json!({
        "oid": OID, "subject": "Add b", "author": "Ada",
        "authored_at": "2026-12-10 23:00 +0100", "authored_seconds": 1_765_400_000,
        "parents": [], "refs": []
    });
    let error = serde_json::from_value::<HistoryPage>(json!({
        "entries": [entry], "has_more": false, "total": 0, "ref_tips": [],
    }))
    .expect_err("a total below the page is refused");
    assert!(error.to_string().contains("in all"), "{error}");
}

#[test]
fn a_commit_description_derives_its_short_id_again() {
    let mut json = description_json();
    json["metadata"]["short_id"] = json!("spoofed");
    let description: CommitDescription = value(json);
    assert_eq!(description.metadata().short_id(), "0123456");
}

#[test]
fn a_detached_head_that_does_not_abbreviate_its_commit_is_refused() {
    let summary = |short_oid: &str| {
        serde_json::from_value::<RepositoryOpen>(json!({"Ready": {
            "id": "/srv/repo/.git", "path": "/srv/repo", "workdir": "/srv/repo",
            "head": {"Detached": {"short_oid": short_oid}}, "head_oid": OID,
        }}))
    };
    assert!(summary("0123456").is_ok());
    let error = summary("spoofed").expect_err("a disagreeing short id is refused");
    assert!(error.to_string().contains("abbreviate"), "{error}");
}

#[test]
fn a_text_side_at_the_bound_fits_one_frame() {
    let text = "a".repeat(MAX_TEXT_SIDE_BYTES);
    let file = ChangedFile::new(
        FileId::new("a"),
        FileSide::Missing,
        FileSide::present("a", Content::text(text)),
    );
    let comparison = Comparison::new(
        ComparisonId::new("c"),
        Snapshot::new(SnapshotId::new("o"), "o"),
        Snapshot::new(SnapshotId::new("m"), "m"),
        [file],
    );
    let branch = BranchComparison::new(
        PinnedRevision::new("main", PARENT),
        PinnedRevision::new("topic", OID),
        None,
        BranchComparisonMode::TipToTip,
        comparison,
    )
    .expect("tip to tip needs no merge base");
    answer_trips(Answer::Branch(Ok(branch)));
}

fn modified_side(frame: &mut Value) -> &mut Value {
    &mut frame["answer"]["Branch"]["Ok"]["comparison"]["files"][0]["modified"]
}

#[test]
fn a_text_side_over_the_bound_is_refused() {
    let error = answer_is_refused(
        Answer::Branch(Ok(branch(BranchComparisonMode::MergeBase))),
        |frame| {
            modified_side(frame)["Present"]["content"]["Text"] =
                Value::String("a".repeat(MAX_TEXT_SIDE_BYTES + 1));
        },
    );
    assert!(error.contains("text side"), "{error}");
}

fn artifact(frame: &mut Value) -> &mut Value {
    &mut frame["answer"]["Branch"]["Ok"]["comparison"]["files"][1]["modified"]["Present"]["content"]
        ["Artifact"]["bytes"]
}

#[test]
fn an_artifact_over_the_bound_or_not_canonical_base64_is_refused() {
    let over = proofread_comparison::base64::encode(&vec![0; MAX_ARTIFACT_SIDE_BYTES + 1]);
    let answer = || Answer::Branch(Ok(branch(BranchComparisonMode::MergeBase)));
    let error = answer_is_refused(answer(), |frame| *artifact(frame) = Value::String(over));
    assert!(error.contains("at most"), "{error}");
    let error = answer_is_refused(answer(), |frame| *artifact(frame) = json!("QR=="));
    assert!(error.contains("canonical base64"), "{error}");
    let error = answer_is_refused(answer(), |frame| *artifact(frame) = json!([1, 2, 3]));
    assert!(error.contains("base64"), "{error}");
}

#[test]
fn a_changed_file_with_no_present_side_is_refused() {
    let error = answer_is_refused(
        Answer::Branch(Ok(branch(BranchComparisonMode::TipToTip))),
        |frame| {
            let file = &mut frame["answer"]["Branch"]["Ok"]["comparison"]["files"][0];
            file["original"] = json!("Missing");
            file["modified"] = json!("Missing");
        },
    );
    assert!(error.contains("missing from both sides"), "{error}");
}

#[test]
fn a_comparison_listing_one_file_twice_is_refused() {
    let error = answer_is_refused(
        Answer::Branch(Ok(branch(BranchComparisonMode::TipToTip))),
        |frame| {
            let files = &mut frame["answer"]["Branch"]["Ok"]["comparison"]["files"];
            files[1]["id"] = files[0]["id"].clone();
        },
    );
    assert!(error.contains("listed twice"), "{error}");
}

#[test]
fn a_file_history_entry_with_no_change_is_refused() {
    let page: FileHistoryPage = value(file_history_json(renamed_change()));
    let error = answer_is_refused(Answer::FileHistory(Ok(page)), |frame| {
        frame["answer"]["FileHistory"]["Ok"]["entries"][0]["changes"] = json!([]);
    });
    assert!(error.contains("no change"), "{error}");
}

#[test]
fn a_file_path_that_is_not_a_display_path_is_refused() {
    let page: FileHistoryPage = value(file_history_json(renamed_change()));
    let error = answer_is_refused(Answer::FileHistory(Ok(page)), |frame| {
        frame["answer"]["FileHistory"]["Ok"]["entries"][0]["changes"][0]["path"] = json!("a\\9");
    });
    assert!(error.contains("not a file path"), "{error}");
}

#[test]
fn a_merge_base_comparison_with_no_merge_base_is_refused() {
    let error = answer_is_refused(
        Answer::Branch(Ok(branch(BranchComparisonMode::MergeBase))),
        |frame| {
            frame["answer"]["Branch"]["Ok"]["merge_base"] = Value::Null;
        },
    );
    assert!(error.contains("no merge base"), "{error}");
}

#[test]
fn a_history_request_from_an_older_build_names_no_hidden_refs() {
    let request: Request = value(json!({
        "ReadHistoryAt": {
            "path": "/srv/repo", "target": null, "after": null, "limit": 50
        }
    }));
    let Request::ReadHistoryAt {
        target,
        hidden_names,
        hidden_prefixes,
        ..
    } = request
    else {
        panic!("a history read");
    };
    assert_eq!(target, None);
    assert!(hidden_names.is_empty(), "a missing field reads as none");
    assert!(hidden_prefixes.is_empty(), "a missing field reads as none");
}

#[test]
fn a_branch_request_from_an_older_build_reads_its_missing_name() {
    let old: BranchRequest = value(json!({
        "base": {"name": "main", "id": PARENT},
        "head": {"name": "topic", "id": OID},
        "mode": "MergeBase",
    }));
    assert_eq!(old.on(), None);
    assert_eq!(old.shape(), None);
    assert_eq!(old.base().id(), PARENT);

    let named = value::<BranchRequest>(json!({
        "base": {"name": "main", "id": PARENT},
        "head": {"name": "topic", "id": OID},
        "mode": "MergeBase",
        "on": "agent/topic",
        "shape": {"preset": "Range", "oldest": PARENT, "reviewed_on": null},
    }));
    assert_eq!(named.on(), Some("agent/topic"));
    let shape = named.shape().expect("a shape");
    assert_eq!(shape.preset, proofread_comparison::ReviewPreset::Range);
    assert_eq!(shape.oldest.as_deref(), Some(PARENT));
    request_trips(Request::ReadBranchComparison {
        path: PathBuf::from("/srv/repo"),
        request: named,
    });
}

#[test]
fn a_history_answer_beyond_the_bounds_is_refused_when_it_is_read() {
    let error = refused_line(
        br#"{"id":11,"answer":{"NewSince":{"Ok":{"count":-1,"rewritten":false}}}}"#.to_vec(),
    );
    assert!(!error.is_empty(), "a negative count is not a count");
}

#[test]
fn a_frame_over_the_cap_is_refused_before_it_is_read_or_sent() {
    let mut long = b"{\"id\":11,\"answer\":{\"Refused\":\"".to_vec();
    long.resize(MAX_FRAME_BYTES + 1, b'x');
    long.extend_from_slice(b"\"}}\n");
    assert!(matches!(
        read_frame::<AnswerFrame>(&mut long.as_slice()),
        Err(FrameError::TooLarge)
    ));
    let answer = AnswerFrame {
        id: 11,
        answer: Answer::Refused("x".repeat(MAX_FRAME_BYTES)),
    };
    assert!(matches!(encode_frame(&answer), Err(FrameError::TooLarge)));
    let mut sent = Vec::new();
    assert!(write_frame(&mut sent, &answer).is_err());
    assert!(sent.is_empty(), "nothing of an over-cap message is written");
}

#[test]
fn a_malformed_or_truncated_frame_is_an_error() {
    let error = refused_line(br#"{"id":11,"answer":{"NoSuchAnswer":1}}"#.to_vec());
    assert!(error.contains("NoSuchAnswer"), "{error}");
    refused_line(br#"{"id":11,"answer":{"History":{"Ok":{"entries":[]}}}}"#.to_vec());
    assert!(matches!(
        read_frame::<AnswerFrame>(&mut &b"not json\n"[..]),
        Err(FrameError::Malformed(_))
    ));
    let line = encode_frame(&AnswerFrame {
        id: 11,
        answer: Answer::Branch(Ok(branch(BranchComparisonMode::MergeBase))),
    })
    .expect("within the bound");
    let cut = &line[..line.len() / 2];
    assert!(matches!(
        read_frame::<AnswerFrame>(&mut &cut[..]),
        Err(FrameError::Truncated)
    ));
}

/// A path that is not UTF-8, as a Unix host can send one.
#[cfg(unix)]
fn odd_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;

    std::ffi::OsString::from_vec(bytes.to_vec()).into()
}

/// Windows cannot name such a path, and reads one with its odd bytes replaced.
#[cfg(not(unix))]
fn odd_path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}
