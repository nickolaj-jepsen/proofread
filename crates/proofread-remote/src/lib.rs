use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use proofread_comparison::{
    ChangedFile, Comparison, Content, FileId, FileSide, ReadLater, UnloadedContent,
};
use proofread_git::{HiddenRefs, HistoryScope, Problem};
use proofread_language::{Ask, Languages, MAX_SOURCE_BYTES, Progress};
use proofread_remote_protocol::{
    Answer, AnswerFrame, FrameError, FrameId, Hello, MAX_FRAME_BYTES, MAX_HIDDEN_REFS,
    MAX_HOLDING_BRANCHES, MAX_REF_NAME_BYTES, Request, RequestFrame, RequestId, ReviewSide,
    SideReview, encode_frame, read_frame, read_line, write_frame,
};

/// Half the frame bound: the rest is left for the review's paths, ids,
/// commits and escaping of what is not content.
pub const CONTENT_BUDGET: usize = MAX_FRAME_BYTES / 2;

pub fn serve(input: impl Read, output: impl Write + Send) -> io::Result<()> {
    serve_with_budget(input, output, CONTENT_BUDGET)
}

pub fn serve_with_budget(
    input: impl Read,
    output: impl Write + Send,
    budget: usize,
) -> io::Result<()> {
    Helper::new(budget).serve(&Hello::current(), input, output)
}

/// With these in place of the ones it would make.
pub fn serve_with_languages(
    input: impl Read,
    output: impl Write + Send,
    languages: Languages,
) -> io::Result<()> {
    let helper = Helper {
        languages: OnceLock::from(Some(languages)),
        ..Helper::new(CONTENT_BUDGET)
    };
    helper.serve(&Hello::current(), input, output)
}

pub fn serve_as(hello: &Hello, input: impl Read, output: impl Write + Send) -> io::Result<()> {
    Helper::new(CONTENT_BUDGET).serve(hello, input, output)
}

/// What lasts as long as one connection, the language servers included.
struct Helper {
    budget: usize,
    /// Made when something is asked of them, and `None` without a cache folder.
    languages: OnceLock<Option<Languages>>,
}

impl Helper {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            languages: OnceLock::new(),
        }
    }

    /// Ends the language servers with the connection.
    fn serve(self, hello: &Hello, input: impl Read, output: impl Write + Send) -> io::Result<()> {
        serve_with(hello, input, output, &|request| answer(request, &self))
    }

    fn languages(&self) -> Result<&Languages, Problem> {
        self.languages
            .get_or_init(|| {
                let cache = cache_folder(|name| std::env::var_os(name).map(PathBuf::from))?;
                Some(Languages::new(cache, std::env::vars_os().collect()))
            })
            .as_ref()
            .ok_or_else(|| {
                Problem::new("There is no home folder on this host to copy the code to.")
            })
    }

    fn ask_language(&self, path: PathBuf, mut ask: Ask) -> Result<Progress, Problem> {
        ask.check().map_err(Problem::new)?;
        // They were chosen on another computer, and may be only there.
        ask.programs.retain(|_, program| program.is_file());
        let tree = ask.tree.id.clone();
        Ok(self.languages()?.ask(&ask, move |folder| {
            proofread_git::write_tree(&path, &tree, folder)
                .map(drop)
                .map_err(|problem| problem.message().to_owned())
        }))
    }
}

fn cache_folder(variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let absolute = |name| variable(name).filter(|path| path.is_absolute());
    let caches = absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")))?;
    Some(caches.join("proofread"))
}

fn read_tree_file(path: &Path, tree: &str, file: &str) -> Result<String, Problem> {
    let bytes = proofread_git::read_tree_file(path, tree, file, MAX_SOURCE_BYTES)?;
    String::from_utf8(bytes)
        .map_err(|_| Problem::new(format!("{file} can't be shown: it is not text in UTF-8.")))
}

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

fn answer(request: Request, helper: &Helper) -> Answer {
    let budget = helper.budget;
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
        Request::SearchHistory {
            path,
            target,
            hidden_names,
            hidden_prefixes,
            search,
            after,
            limit,
        } => Answer::HistorySearch(search_history(
            HistoryRequest {
                path: &path,
                target: target.as_deref(),
                hidden_names,
                hidden_prefixes,
                after: after.as_deref(),
                limit,
            },
            &search,
        )),
        Request::NewSince { path, was, tip } => {
            Answer::NewSince(proofread_git::read_new_since(&path, &was, &tip))
        }
        Request::CountFiles { path, commits } => {
            Answer::FileCounts(proofread_git::count_files(&path, &commits))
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
        Request::Fetch { path, remote } => Answer::Fetch(fetch(&path, remote.as_deref())),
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
        Request::AskLanguage { path, ask } => Answer::Language(helper.ask_language(path, ask)),
        Request::ReadTreeFile { path, tree, file } => {
            Answer::SourceText(read_tree_file(&path, &tree, &file))
        }
        Request::ReadOutside { source } => Answer::SourceText(
            helper
                .languages()
                .and_then(|languages| languages.read_outside(&source).map_err(Problem::new)),
        ),
        Request::StopLanguages { repository } => {
            if let Some(Some(languages)) = helper.languages.get() {
                languages.stop(&repository);
            }
            Answer::LanguagesStopped
        }
        _ => Answer::Refused("The helper on this host cannot answer this request.".to_owned()),
    }
}

struct HistoryRequest<'a> {
    path: &'a Path,
    target: Option<&'a str>,
    hidden_names: Vec<String>,
    hidden_prefixes: Vec<String>,
    after: Option<&'a str>,
    limit: usize,
}

fn read_history(request: HistoryRequest<'_>) -> Result<proofread_git::HistoryPage, Problem> {
    let hidden = hidden_refs(request.hidden_names, request.hidden_prefixes)?;
    let scope = match request.target {
        Some(name) => HistoryScope::Ref(name),
        None => HistoryScope::Visible { hidden: &hidden },
    };
    proofread_git::read_history_at(request.path, scope, request.after, request.limit)
}

fn search_history(
    request: HistoryRequest<'_>,
    search: &proofread_git::HistorySearch,
) -> Result<proofread_git::HistorySearchPage, Problem> {
    let hidden = hidden_refs(request.hidden_names, request.hidden_prefixes)?;
    let scope = match request.target {
        Some(name) => HistoryScope::Ref(name),
        None => HistoryScope::Visible { hidden: &hidden },
    };
    proofread_git::search_history(request.path, scope, search, request.after, request.limit)
}

/// A hidden set past [`MAX_HIDDEN_REFS`], or a ref name past
/// [`MAX_REF_NAME_BYTES`], is refused with a problem: ignoring it would show
/// commits the reviewer hid.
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

fn fetch(path: &Path, remote: Option<&str>) -> proofread_git::FetchOutcome {
    if remote.is_some_and(|name| name.len() > MAX_REF_NAME_BYTES) {
        return proofread_git::FetchOutcome::Refused {
            reason: format!(
                "The helper cannot fetch a remote name longer than {MAX_REF_NAME_BYTES} bytes."
            ),
        };
    }
    let never = std::sync::atomic::AtomicBool::new(false);
    proofread_git::fetch_repository(path, remote, &never)
}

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

/// Only that request fails; an oversized line would end the whole connection.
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
