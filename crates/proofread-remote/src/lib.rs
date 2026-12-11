//! Proofread's helper on a remote host.
//!
//! [`serve`] answers the app's requests (`proofread_remote_protocol`) by
//! running the same `proofread-git` reads the app runs locally. It reads
//! requests until its input ends, then returns: the helper lives only as long
//! as the connection that started it.
//!
//! Each request is answered on its own thread, so a slow read does not hold
//! back the others, and each opens and drops its own repository as the app
//! does.
//!
//! A review's content travels in its one answer, so a commit or branch review
//! whose sides would not fit in a frame keeps loaded content only up to
//! [`CONTENT_BUDGET`]; the sides after it arrive unloaded, as a side too large
//! to read does locally.

use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::sync::Mutex;

use proofread_comparison::{
    ChangedFile, Comparison, Content, FileId, FileSide, ReadLater, UnloadedContent,
};
use proofread_git::{HiddenRefs, HistoryScope, Problem};
use proofread_remote_protocol::{
    Answer, AnswerFrame, FrameError, FrameId, Hello, MAX_FRAME_BYTES, MAX_HIDDEN_REFS,
    MAX_HOLDING_BRANCHES, MAX_REF_NAME_BYTES, Request, RequestFrame, RequestId, ReviewSide,
    SideReview, encode_frame, read_frame, read_line, write_frame,
};

/// The most loaded content, in encoded bytes, one review's answer carries.
///
/// Half the frame bound: the rest is left for the review's paths, ids,
/// commits and escaping of what is not content.
pub const CONTENT_BUDGET: usize = MAX_FRAME_BYTES / 2;

/// Answer requests read from `input` on `output` until `input` ends.
///
/// Both sides open with a [`Hello`]; a peer of another build is refused with
/// an error naming both. A line that is not a request but carries an id is
/// answered with [`Answer::Refused`]; one with no id ends the connection.
pub fn serve(input: impl Read, output: impl Write + Send) -> io::Result<()> {
    serve_with_budget(input, output, CONTENT_BUDGET)
}

/// [`serve`], keeping a review's loaded content up to `budget` encoded bytes
/// instead of [`CONTENT_BUDGET`]: a test sees the sides past it without
/// writing megabytes.
pub fn serve_with_budget(
    input: impl Read,
    output: impl Write + Send,
    budget: usize,
) -> io::Result<()> {
    serve_with(&Hello::current(), input, output, &move |request| {
        answer(request, budget)
    })
}

/// [`serve`], greeting with `hello` and serving only an app that expects
/// that build: the binary greets with its own file's build id.
pub fn serve_as(hello: &Hello, input: impl Read, output: impl Write + Send) -> io::Result<()> {
    serve_with(hello, input, output, &|request| {
        answer(request, CONTENT_BUDGET)
    })
}

/// [`serve_as`], answering each request with `answer`.
fn serve_with(
    ours: &Hello,
    input: impl Read,
    output: impl Write + Send,
    answer: &(dyn Fn(Request) -> Answer + Sync),
) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let output = Mutex::new(output);
    send(&output, ours)?;
    let hello: Hello = match read_frame(&mut input) {
        Ok(Some(hello)) => hello,
        Ok(None) => return Ok(()),
        Err(error) => return Err(io::Error::other(error.to_string())),
    };
    hello.check(ours).map_err(io::Error::other)?;
    std::thread::scope(|scope| {
        loop {
            let line = match read_line(&mut input) {
                Ok(Some(line)) => line,
                Ok(None) => return Ok(()),
                Err(FrameError::Io(error)) => return Err(error),
                Err(error) => return Err(io::Error::other(error.to_string())),
            };
            match serde_json::from_slice::<RequestFrame>(&line) {
                Ok(RequestFrame { id, request }) => {
                    let output = &output;
                    scope.spawn(move || {
                        let line = answer_line(id, answer(request));
                        // A peer that has gone cannot be told.
                        send_line(output, &line).ok();
                    });
                }
                Err(error) => {
                    let Ok(FrameId { id }) = serde_json::from_slice(&line) else {
                        return Err(io::Error::other(format!(
                            "a request could not be read: {error}"
                        )));
                    };
                    let answer = Answer::Refused(format!(
                        "The helper on this host does not understand the request: {error}"
                    ));
                    send(&output, &AnswerFrame { id, answer })?;
                }
            }
        }
    })
}

/// Run one request's read.
fn answer(request: Request, budget: usize) -> Answer {
    match request {
        Request::Open { path } => Answer::Open(proofread_git::open(&path)),
        Request::ReadHistoryAt {
            path,
            target,
            hidden_names,
            hidden_prefixes,
            after,
            limit,
        } => Answer::History(read_history(HistoryRequest {
            path: &path,
            target: target.as_deref(),
            hidden_names,
            hidden_prefixes,
            after: after.as_deref(),
            limit,
        })),
        Request::NewSince { path, was, tip } => {
            Answer::NewSince(proofread_git::read_new_since(&path, &was, &tip))
        }
        Request::CommitHolding {
            path,
            commit,
            branches,
            default,
        } => Answer::CommitHolding(read_holding(&path, &commit, branches, default)),
        Request::CommitsBetween { path, base, tip } => {
            Answer::CommitsBetween(proofread_git::commits_between(&path, &base, &tip))
        }
        Request::Nearby { path } => Answer::Nearby(proofread_git::nearby(&path)),
        Request::ReadNavigation { path } => {
            Answer::Navigation(proofread_git::read_navigation(&path))
        }
        Request::DescribeCommit { path, oid } => {
            Answer::Commit(proofread_git::describe_commit(&path, &oid))
        }
        Request::ReadCommitBased { path, oid, base } => Answer::CommitReview(
            proofread_git::read_commit_based(&path, &oid, &base).map(|review| {
                let comparison = within_budget(review.comparison(), budget);
                review.with_comparison(comparison)
            }),
        ),
        Request::ReadFileHistory {
            path,
            file,
            after,
            limit,
        } => Answer::FileHistory(proofread_git::read_file_history_after(
            &path,
            &file,
            after.as_deref(),
            limit,
        )),
        Request::PinRevision { path, revision } => {
            Answer::Pinned(proofread_git::pin_revision(&path, &revision))
        }
        Request::CheckBranchTips { path, base, head } => {
            Answer::Tips(proofread_git::check_branch_tips(&path, &base, &head))
        }
        Request::ReadBranchComparison { path, request } => Answer::Branch(
            proofread_git::read_branch_comparison(&path, &request).map(|branch| {
                let comparison = within_budget(branch.comparison(), budget);
                branch.with_comparison(comparison)
            }),
        ),
        Request::ReadRemotes { path } => Answer::Remotes(proofread_git::read_remotes(&path)),
        Request::ReadSide {
            path,
            review,
            file,
            side,
            blob,
        } => Answer::Side(match blob {
            Some(blob) => proofread_git::read_side_content(&path, &blob.id, blob.mode.as_deref()),
            None => read_side(&path, &review, &file, side),
        }),
        // A request a newer protocol declares and this helper does not answer.
        _ => Answer::Refused("The helper on this host cannot answer this request.".to_owned()),
    }
}

/// One history read as the wire carries it.
struct HistoryRequest<'a> {
    path: &'a Path,
    /// The ref inspected, or none for the visible graph.
    target: Option<&'a str>,
    /// The refs hidden by their own full name.
    hidden_names: Vec<String>,
    /// The prefixes that hide every ref under them.
    hidden_prefixes: Vec<String>,
    after: Option<&'a str>,
    limit: usize,
}

/// Read one page of history under the scope the request names.
///
/// An inspected ref walks that ref's own commits; otherwise the walk starts
/// from every tip except the hidden ones, exactly as the app reads a local
/// repository. A hidden set past [`MAX_HIDDEN_REFS`], or a ref name past
/// [`MAX_REF_NAME_BYTES`], is refused with a problem: ignoring it would show
/// commits the reviewer hid.
fn read_history(request: HistoryRequest<'_>) -> Result<proofread_git::HistoryPage, Problem> {
    let hidden = hidden_refs(request.hidden_names, request.hidden_prefixes)?;
    let scope = match request.target {
        Some(name) => HistoryScope::Ref(name),
        None => HistoryScope::Visible { hidden: &hidden },
    };
    proofread_git::read_history_at(request.path, scope, request.after, request.limit)
}

/// The hidden refs a request names, or why they cannot be read.
fn hidden_refs(names: Vec<String>, prefixes: Vec<String>) -> Result<HiddenRefs, Problem> {
    for name in names.iter().chain(&prefixes) {
        if name.len() > MAX_REF_NAME_BYTES {
            return Err(Problem::new(format!(
                "The helper cannot hide a ref name longer than {MAX_REF_NAME_BYTES} bytes."
            )));
        }
    }
    if names.len() > MAX_HIDDEN_REFS || prefixes.len() > MAX_HIDDEN_REFS {
        return Err(Problem::new(format!(
            "The helper cannot hide more than {MAX_HIDDEN_REFS} refs."
        )));
    }
    Ok(HiddenRefs::from_parts(names, prefixes))
}

/// Which of `branches` hold `commit`, as one holding request asks it.
///
/// Each branch is a walk of the commit graph on this host, so the list a
/// request names is bounded ([`MAX_HOLDING_BRANCHES`]): a menu with more
/// branches asks in batches instead of making one request walk them all.
fn read_holding(
    path: &Path,
    commit: &str,
    branches: Vec<proofread_git::RefTip>,
    default: Option<proofread_git::RefTip>,
) -> Result<proofread_git::CommitHolding, Problem> {
    if branches.len() > MAX_HOLDING_BRANCHES {
        return Err(Problem::new(format!(
            "The helper can look for a commit in at most {MAX_HOLDING_BRANCHES} branches at a \
             time."
        )));
    }
    proofread_git::read_commit_holding(path, commit, &branches, default.as_ref())
}

/// One side of one file, read again by itself: the review is read as the app
/// read it, and the side is taken from its comparison.
fn read_side(
    path: &Path,
    review: &SideReview,
    file: &FileId,
    side: ReviewSide,
) -> Result<Content, Problem> {
    let comparison = match review {
        SideReview::Commit { oid, base } => proofread_git::read_commit_based(path, oid, base)?
            .comparison()
            .clone(),
        SideReview::Branch { request } => proofread_git::read_branch_comparison(path, request)?
            .comparison()
            .clone(),
    };
    let changed = comparison
        .file(file)
        .ok_or_else(|| Problem::new("That file is not in the review."))?;
    let side = match side {
        ReviewSide::Original => changed.original(),
        ReviewSide::Modified => changed.modified(),
    };
    side.version()
        .map(|version| version.content().clone())
        .ok_or_else(|| Problem::new("That file has no such side."))
}

/// `comparison` with loaded content kept, in file order, until it would carry
/// more than `budget` encoded bytes; every side after that is unloaded, with
/// its media and schema, so it is never shown as empty text. Paths, modes and
/// content identities stay as they were, so marks still match.
fn within_budget(comparison: &Comparison, budget: usize) -> Comparison {
    let mut spent = 0usize;
    let mut unloaded_any = false;
    let mut fit = |file_id: &FileId, side: &FileSide| -> Option<Content> {
        let content = side.version()?.content();
        if matches!(content, Content::Unloaded(_)) {
            return None;
        }
        let cost = encoded_len(content);
        if spent.saturating_add(cost) <= budget {
            spent += cost;
            return None;
        }
        unloaded_any = true;
        // Left to be read when its file is opened: `ReadSide` answers it.
        Some(Content::Unloaded(
            UnloadedContent::unknown_size(content.media_type(), content.schema())
                .read_later(ReadLater::new(file_id.as_str(), None)),
        ))
    };
    let files: Vec<ChangedFile> = comparison
        .files()
        .iter()
        .map(|file| {
            let original = fit(file.id(), file.original());
            let modified = fit(file.id(), file.modified());
            if original.is_none() && modified.is_none() {
                file.clone()
            } else {
                file.with_content(original, modified)
            }
        })
        .collect();
    if !unloaded_any {
        return comparison.clone();
    }
    let fitted = Comparison::new(
        comparison.id().clone(),
        comparison.original().clone(),
        comparison.modified().clone(),
        files,
    );
    match comparison.files_note() {
        Some(note) => fitted.with_files_note(note),
        None => fitted,
    }
}

/// How many bytes `content` takes in a frame.
fn encoded_len(content: &Content) -> usize {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // Content always serializes; a failure would count as nothing sent.
    serde_json::to_writer(&mut count, content).ok();
    count.0
}

/// The line that answers request `id`: the answer, or, when the answer is too
/// large for the app to read, a refusal that says so. Only that request fails;
/// an oversized line would end the whole connection.
fn answer_line(id: RequestId, answer: Answer) -> Vec<u8> {
    encode_frame(&AnswerFrame { id, answer }).unwrap_or_else(|error| {
        let answer = Answer::Refused(format!("The helper could not send its answer: {error}."));
        encode_frame(&AnswerFrame { id, answer })
            .expect("a short refusal is within the frame bound")
    })
}

fn send_line(output: &Mutex<impl Write>, line: &[u8]) -> io::Result<()> {
    let mut output = output
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    output.write_all(line)?;
    output.flush()
}

fn send(output: &Mutex<impl Write>, message: &impl serde::Serialize) -> io::Result<()> {
    let mut output = output
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_frame(&mut *output, message)
}

#[cfg(test)]
mod tests;
