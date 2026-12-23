use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proofread_comparison::{BranchComparison, Content, FileId, PinnedRevision};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    FetchOutcome, FileHistoryPage, FileHistoryPath, HiddenRefs, HistoryPage, HistoryScope,
    HistorySearch, HistorySearchPage, NavigationCatalog, NewSince, Problem, RefTip, RemoteAddress,
    RepositoryOpen,
};
use proofread_language::{Ask, MAX_SOURCE_BYTES, Progress, Source};
use proofread_remote_protocol::{
    Answer, MAX_HOLDING_BRANCHES, MAX_REFUSAL_BYTES, Request, ReviewSide, SideBlob, SideReview,
};

use crate::connection::CallFailure;
use crate::{Alias, Connection, Connector, Deadlines, Setup};

/// The most commits a host may claim its history holds: the total sizes a
/// list, so a peer's made-up count must not size it.
const MAX_HISTORY_TOTAL: usize = 10_000_000;

pub struct RemoteHosts {
    connector: Arc<dyn Connector>,
    deadlines: Deadlines,
    connections: Mutex<HashMap<Alias, Arc<Slot>>>,
    asking: Mutex<Vec<Asking>>,
}

/// A question about a name that a helper is working on.
struct Asking {
    alias: Alias,
    ask: Ask,
    /// When the connection was opened, which tells one from the next.
    connection: Instant,
    asked: Instant,
}

/// How long somebody may take to come back for an answer and still be told that
/// the host lost the question meanwhile.
const STILL_ASKING: Duration = Duration::from_secs(30);

type Slot = Mutex<Option<Arc<Connection>>>;

impl RemoteHosts {
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        Self {
            connector,
            deadlines: Deadlines::default(),
            connections: Mutex::new(HashMap::new()),
            asking: Mutex::default(),
        }
    }

    pub fn with_deadlines(mut self, deadlines: Deadlines) -> Self {
        self.deadlines = deadlines;
        self
    }

    pub fn connection(&self, alias: &Alias) -> Result<Arc<Connection>, Problem> {
        self.connection_reporting(alias, &Setup::quiet())
    }

    fn connection_reporting(
        &self,
        alias: &Alias,
        setup: &Setup<'_>,
    ) -> Result<Arc<Connection>, Problem> {
        let slot = Arc::clone(
            self.connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .entry(alias.clone())
                .or_default(),
        );
        // Held while connecting, so two reads never start two helpers for one
        // host; other hosts have their own.
        let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(connection) = slot.as_ref()
            && !connection.is_closed()
        {
            return Ok(Arc::clone(connection));
        }
        // A closed connection is let go first: its process is already reaped.
        *slot = None;
        let connection = Arc::new(Connection::open_reporting(
            self.connector.as_ref(),
            alias,
            self.deadlines,
            setup,
        )?);
        *slot = Some(Arc::clone(&connection));
        Ok(connection)
    }

    pub fn open(&self, alias: &Alias, path: &Path) -> RepositoryOpen {
        self.open_reporting(alias, path, &Setup::quiet())
    }

    pub fn open_reporting(&self, alias: &Alias, path: &Path, setup: &Setup<'_>) -> RepositoryOpen {
        let request = Request::Open {
            path: path.to_path_buf(),
        };
        let unusable = |problem: String| RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem,
        };
        match self.call_reporting(alias, request, setup) {
            Ok(Answer::Open(RepositoryOpen::Unusable { problem, .. })) => {
                unusable(bounded_problem(problem))
            }
            Ok(Answer::Open(opened)) => opened,
            Ok(other) => unusable(unexpected(alias, other).message().to_owned()),
            Err(problem) => unusable(problem.message().to_owned()),
        }
    }

    pub fn read_history_at(
        &self,
        alias: &Alias,
        path: &Path,
        target: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, Problem> {
        let shown = HiddenRefs::new();
        let scope = match target {
            Some(name) => HistoryScope::Ref(name),
            None => HistoryScope::Visible { hidden: &shown },
        };
        self.read_history_scoped(alias, path, scope, after, limit)
    }

    pub fn read_history_scoped(
        &self,
        alias: &Alias,
        path: &Path,
        scope: HistoryScope<'_>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, Problem> {
        let (target, hidden_names, hidden_prefixes) = scope_parts(scope);
        let request = Request::ReadHistoryAt {
            path: path.to_path_buf(),
            target,
            hidden_names,
            hidden_prefixes,
            after: after.map(str::to_owned),
            limit,
        };
        match self.call(alias, request)? {
            Answer::History(page) => page.map(|page| page.with_total_at_most(MAX_HISTORY_TOTAL)),
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn search_history(
        &self,
        alias: &Alias,
        path: &Path,
        scope: HistoryScope<'_>,
        search: &HistorySearch,
        after: Option<&str>,
        limit: usize,
    ) -> Result<HistorySearchPage, Problem> {
        let (target, hidden_names, hidden_prefixes) = scope_parts(scope);
        let request = Request::SearchHistory {
            path: path.to_path_buf(),
            target,
            hidden_names,
            hidden_prefixes,
            search: search.clone(),
            after: after.map(str::to_owned),
            limit,
        };
        match self.call(alias, request)? {
            Answer::HistorySearch(page) => {
                page.map(|page| page.with_total_at_most(MAX_HISTORY_TOTAL))
            }
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn read_new_since(
        &self,
        alias: &Alias,
        path: &Path,
        was: &str,
        tip: &str,
    ) -> Result<NewSince, Problem> {
        let request = Request::NewSince {
            path: path.to_path_buf(),
            was: was.to_owned(),
            tip: tip.to_owned(),
        };
        match self.call(alias, request)? {
            Answer::NewSince(new_since) => {
                new_since.map(|new_since| new_since.with_count_at_most(MAX_HISTORY_TOTAL))
            }
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn count_files(
        &self,
        alias: &Alias,
        path: &Path,
        commits: &[String],
    ) -> Result<Vec<Option<usize>>, Problem> {
        let request = Request::CountFiles {
            path: path.to_path_buf(),
            commits: commits.to_vec(),
        };
        match self.call(alias, request)? {
            Answer::FileCounts(counts) => counts,
            other => Err(unexpected(alias, other)),
        }
    }

    /// One batch that fails fails the read: a partial list would silently
    /// claim the branches it never looked in hold nothing.
    pub fn read_commit_holding(
        &self,
        alias: &Alias,
        path: &Path,
        commit: &str,
        branches: &[RefTip],
        default: Option<&RefTip>,
    ) -> Result<CommitHolding, Problem> {
        // Even with no branch to look in, one request is made: it answers the
        // commit's own facts — its first parent and whether the default branch
        // holds it — and every answer goes through the same check.
        let nothing: &[RefTip] = &[];
        let batches: Vec<&[RefTip]> = if branches.is_empty() {
            vec![nothing]
        } else {
            branches.chunks(MAX_HOLDING_BRANCHES).collect()
        };
        let mut holding: Option<CommitHolding> = None;
        for batch in batches {
            let request = Request::CommitHolding {
                path: path.to_path_buf(),
                commit: commit.to_owned(),
                branches: batch.to_vec(),
                default: default.cloned(),
            };
            let read = match self.call(alias, request)? {
                Answer::CommitHolding(holding) => holding,
                other => return Err(unexpected(alias, other)),
            }?;
            let read = read
                .holders_among(batch)
                .with_counts_at_most(MAX_HISTORY_TOTAL);
            holding = Some(match holding {
                Some(first) => first.with_holders_from(read),
                None => read,
            });
        }
        holding.ok_or_else(|| {
            Problem::new("The helper was never asked which branches hold the commit.")
        })
    }

    pub fn commits_between(
        &self,
        alias: &Alias,
        path: &Path,
        base: &str,
        tip: &str,
    ) -> Result<usize, Problem> {
        let request = Request::CommitsBetween {
            path: path.to_path_buf(),
            base: base.to_owned(),
            tip: tip.to_owned(),
        };
        match self.call(alias, request)? {
            Answer::CommitsBetween(count) => count.map(|count| count.min(MAX_HISTORY_TOTAL)),
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn read_navigation(
        &self,
        alias: &Alias,
        path: &Path,
    ) -> Result<NavigationCatalog, Problem> {
        let request = Request::ReadNavigation {
            path: path.to_path_buf(),
        };
        match self.call(alias, request)? {
            Answer::Navigation(catalog) => catalog,
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn describe_commit(
        &self,
        alias: &Alias,
        path: &Path,
        oid: &str,
    ) -> Result<CommitDescription, Problem> {
        let request = Request::DescribeCommit {
            path: path.to_path_buf(),
            oid: oid.to_owned(),
        };
        match self.call(alias, request)? {
            Answer::Commit(description) => description,
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn read_commit_based(
        &self,
        alias: &Alias,
        path: &Path,
        oid: &str,
        base: &ComparisonBase,
    ) -> Result<CommitReview, Problem> {
        let request = Request::ReadCommitBased {
            path: path.to_path_buf(),
            oid: oid.to_owned(),
            base: base.clone(),
        };
        match self.call(alias, request)? {
            Answer::CommitReview(review) => review,
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn read_file_history(
        &self,
        alias: &Alias,
        path: &Path,
        file: &FileHistoryPath,
        after: Option<&str>,
        limit: usize,
    ) -> Result<FileHistoryPage, Problem> {
        let request = Request::ReadFileHistory {
            path: path.to_path_buf(),
            file: file.clone(),
            after: after.map(str::to_owned),
            limit,
        };
        match self.call(alias, request)? {
            Answer::FileHistory(page) => page,
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn check_branch_tips(
        &self,
        alias: &Alias,
        path: &Path,
        base: &PinnedRevision,
        head: &PinnedRevision,
    ) -> Result<BranchTips, Problem> {
        let request = Request::CheckBranchTips {
            path: path.to_path_buf(),
            base: base.clone(),
            head: head.clone(),
        };
        match self.call(alias, request)? {
            Answer::Tips(tips) => tips,
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn read_branch_comparison(
        &self,
        alias: &Alias,
        path: &Path,
        request: &BranchRequest,
    ) -> Result<BranchComparison, Problem> {
        let request = Request::ReadBranchComparison {
            path: path.to_path_buf(),
            request: request.clone(),
        };
        match self.call(alias, request)? {
            Answer::Branch(branch) => branch,
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn read_remotes(&self, alias: &Alias, path: &Path) -> Result<Vec<RemoteAddress>, Problem> {
        let request = Request::ReadRemotes {
            path: path.to_path_buf(),
        };
        match self.call(alias, request)? {
            Answer::Remotes(remotes) => Ok(remotes),
            other => Err(unexpected(alias, other)),
        }
    }

    pub fn fetch(
        &self,
        alias: &Alias,
        path: &Path,
        remote: Option<&str>,
        cancel: &AtomicBool,
    ) -> FetchOutcome {
        let request = Request::Fetch {
            path: path.to_path_buf(),
            remote: remote.map(str::to_owned),
        };
        match self.call_cancellable(alias, request, cancel) {
            Ok(Answer::Fetch(outcome)) => match outcome {
                FetchOutcome::Refused { reason } => FetchOutcome::Refused {
                    reason: bounded_problem(reason),
                },
                FetchOutcome::Failed { reason, summary } => FetchOutcome::Failed {
                    reason: bounded_problem(reason),
                    summary,
                },
                other => other,
            },
            Ok(other) => FetchOutcome::Failed {
                reason: unexpected(alias, other).message().to_owned(),
                summary: None,
            },
            Err(CallFailure::Cancelled) => FetchOutcome::Cancelled { summary: None },
            Err(failure) => FetchOutcome::Failed {
                reason: bounded_problem(failure.into_problem().message().to_owned()),
                summary: None,
            },
        }
    }

    pub fn read_side(
        &self,
        alias: &Alias,
        path: &Path,
        review: &SideReview,
        file: &FileId,
        side: ReviewSide,
        blob: Option<SideBlob>,
    ) -> Result<Content, Problem> {
        let request = Request::ReadSide {
            path: path.to_path_buf(),
            review: review.clone(),
            file: file.clone(),
            side,
            blob,
        };
        match self.call(alias, request)? {
            Answer::Side(content) => content,
            other => Err(unexpected(alias, other)),
        }
    }

    /// How far a question has come. A question that a host had begun with and
    /// lost with the connection is a problem, once: begun again without a word,
    /// it would never end where it is what breaks the connection.
    pub fn ask_language(&self, alias: &Alias, path: &Path, ask: &Ask) -> Result<Progress, Problem> {
        ask.check().map_err(Problem::new)?;
        let request = Request::AskLanguage {
            path: path.to_path_buf(),
            ask: ask.clone(),
        };
        let begun_on = self.take_asking(alias, ask);
        let lost = || {
            Problem::new(format!(
                "Lost the connection to {alias} before there was an answer."
            ))
        };
        let began = Instant::now();
        let mut connection = self.connection(alias)?;
        if begun_on.is_some_and(|begun_on| begun_on != connection.opened()) {
            return Err(lost());
        }
        let mut answered = connection.exchange_quickly(request.clone());
        if matches!(answered, Err(CallFailure::Lost(_))) {
            if begun_on.is_some() {
                return Err(lost());
            }
            if connection.opened() < began {
                connection = self.connection(alias)?;
                answered = connection.exchange_quickly(request);
            }
        }
        let progress = match answered.map_err(CallFailure::into_problem)? {
            Answer::Language(progress) => bounded(progress)?,
            other => return Err(unexpected(alias, other)),
        };
        if !progress.is_sound() {
            return Err(Problem::new(format!(
                "The answer from {alias} could not be read."
            )));
        }
        if matches!(progress, Progress::Working(_)) {
            lock(&self.asking).push(Asking {
                alias: alias.clone(),
                ask: ask.clone(),
                connection: connection.opened(),
                asked: Instant::now(),
            });
        }
        Ok(progress)
    }

    /// The connection on which this was asked before, if it was just now.
    fn take_asking(&self, alias: &Alias, ask: &Ask) -> Option<Instant> {
        let mut asking = lock(&self.asking);
        asking.retain(|it| it.asked.elapsed() < STILL_ASKING);
        let at = asking
            .iter()
            .position(|it| it.alias == *alias && it.ask == *ask)?;
        Some(asking.swap_remove(at).connection)
    }

    pub fn read_tree_file(
        &self,
        alias: &Alias,
        path: &Path,
        tree: &str,
        file: &str,
    ) -> Result<String, Problem> {
        let request = Request::ReadTreeFile {
            path: path.to_path_buf(),
            tree: tree.to_owned(),
            file: file.to_owned(),
        };
        source_text(alias, self.call(alias, request)?)
    }

    pub fn read_outside(&self, alias: &Alias, source: &Source) -> Result<String, Problem> {
        let request = Request::ReadOutside {
            source: source.clone(),
        };
        source_text(alias, self.call(alias, request)?)
    }

    /// Asks nothing of a host that is not connected: its servers are gone.
    pub fn stop_languages(&self, alias: &Alias, repository: &str) {
        let slot = lock(&self.connections).get(alias).cloned();
        let connection = slot.and_then(|slot| lock(&slot).clone());
        if let Some(connection) = connection.filter(|it| !it.is_closed()) {
            let repository = repository.to_owned();
            connection
                .exchange_quickly(Request::StopLanguages { repository })
                .ok();
        }
    }

    fn call(&self, alias: &Alias, request: Request) -> Result<Answer, Problem> {
        self.call_reporting(alias, request, &Setup::quiet())
    }

    /// A connection that was open before the read began may have dropped since
    /// without anyone noticing; when it turns out lost, the read is asked once
    /// more on a new one: every read is safe to repeat.
    fn call_reporting(
        &self,
        alias: &Alias,
        request: Request,
        setup: &Setup<'_>,
    ) -> Result<Answer, Problem> {
        let began = Instant::now();
        let connection = self.connection_reporting(alias, setup)?;
        match connection.exchange(request.clone()) {
            Err(CallFailure::Lost(_)) if connection.opened() < began => self
                .connection_reporting(alias, setup)?
                .exchange(request)
                .map_err(CallFailure::into_problem),
            answered => answered.map_err(CallFailure::into_problem),
        }
    }

    fn call_cancellable(
        &self,
        alias: &Alias,
        request: Request,
        cancel: &AtomicBool,
    ) -> Result<Answer, CallFailure> {
        if cancel.load(Ordering::Relaxed) {
            return Err(CallFailure::Cancelled);
        }
        let began = Instant::now();
        let connection = self
            .connection_reporting(alias, &Setup::quiet())
            .map_err(CallFailure::Failed)?;
        match connection.exchange_cancellable(request.clone(), cancel) {
            Err(CallFailure::Lost(_))
                if connection.opened() < began && !cancel.load(Ordering::Relaxed) =>
            {
                self.connection_reporting(alias, &Setup::quiet())
                    .map_err(CallFailure::Failed)?
                    .exchange_cancellable(request, cancel)
            }
            answered => answered,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn bounded<T>(answer: Result<T, Problem>) -> Result<T, Problem> {
    answer.map_err(|problem| Problem::new(bounded_problem(problem.message().to_owned())))
}

fn source_text(alias: &Alias, answer: Answer) -> Result<String, Problem> {
    match answer {
        Answer::SourceText(text) => {
            let text = bounded(text)?;
            if text.len() > MAX_SOURCE_BYTES {
                return Err(Problem::new(format!(
                    "The file from {alias} is larger than was asked for."
                )));
            }
            Ok(text)
        }
        other => Err(unexpected(alias, other)),
    }
}

fn bounded_problem(mut problem: String) -> String {
    if problem.len() > MAX_REFUSAL_BYTES {
        let mut end = MAX_REFUSAL_BYTES;
        while !problem.is_char_boundary(end) {
            end -= 1;
        }
        problem.truncate(end);
        problem.push('…');
    }
    problem
}

/// A scope as a request names it: the one ref, or the refs not walked from.
fn scope_parts(scope: HistoryScope<'_>) -> (Option<String>, Vec<String>, Vec<String>) {
    match scope {
        HistoryScope::Ref(name) => (Some(name.to_owned()), Vec::new(), Vec::new()),
        HistoryScope::Visible { hidden } => (
            None,
            hidden.names().iter().cloned().collect(),
            hidden.prefixes().iter().cloned().collect(),
        ),
    }
}

fn unexpected(alias: &Alias, answer: Answer) -> Problem {
    match answer {
        Answer::Refused(reason) => Problem::new(reason),
        _ => Problem::new(format!("The helper on {alias} answered another question.")),
    }
}
