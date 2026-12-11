//! The connections to every host in use, and the reads made over them.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use proofread_comparison::{BranchComparison, Content, FileId, PinnedRevision};
use proofread_git::{
    BranchRequest, BranchTips, CommitDescription, CommitHolding, CommitReview, ComparisonBase,
    FileHistoryPage, FileHistoryPath, HiddenRefs, HistoryPage, HistoryScope, NavigationCatalog,
    NewSince, Problem, RefTip, RemoteAddress, RepositoryOpen,
};
use proofread_remote_protocol::{
    Answer, MAX_HOLDING_BRANCHES, MAX_REFUSAL_BYTES, Request, ReviewSide, SideBlob, SideReview,
};

use crate::connection::CallFailure;
use crate::{Alias, Connection, Connector, Deadlines, Setup};

/// The most commits a host may claim its history holds: the total sizes a
/// list, so a peer's made-up count must not size it.
const MAX_HISTORY_TOTAL: usize = 10_000_000;

/// One connection per host, started on the first read and shared by every
/// read after it. A connection that has closed is started again by the next
/// read, and a read that finds its connection lost on the way is asked once
/// more on a new one: every read is safe to repeat.
///
/// Each host is connected under its own lock, so a host that hangs while
/// connecting holds up only its own reads.
///
/// Each read blocks its thread until the helper answers or its deadline
/// passes, so callers make them off the UI thread, as they make local reads.
pub struct RemoteHosts {
    connector: Arc<dyn Connector>,
    deadlines: Deadlines,
    connections: Mutex<HashMap<Alias, Arc<Slot>>>,
}

/// One host's connection, while it has one.
type Slot = Mutex<Option<Arc<Connection>>>;

impl RemoteHosts {
    /// Reach hosts through `connector`, with the default [`Deadlines`].
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        Self {
            connector,
            deadlines: Deadlines::default(),
            connections: Mutex::new(HashMap::new()),
        }
    }

    /// Wait for each host and each answer within `deadlines` instead.
    pub fn with_deadlines(mut self, deadlines: Deadlines) -> Self {
        self.deadlines = deadlines;
        self
    }

    /// The open connection to `alias`, started if there is none.
    pub fn connection(&self, alias: &Alias) -> Result<Arc<Connection>, Problem> {
        self.connection_reporting(alias, &Setup::quiet())
    }

    /// [`Self::connection`], telling `setup` when starting it sets the host
    /// up first.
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

    /// `proofread_git::open` of `path` on `alias`.
    pub fn open(&self, alias: &Alias, path: &Path) -> RepositoryOpen {
        self.open_reporting(alias, path, &Setup::quiet())
    }

    /// [`Self::open`], telling `setup` when connecting sets the host up
    /// first, as the first connect after an update does.
    pub fn open_reporting(&self, alias: &Alias, path: &Path, setup: &Setup<'_>) -> RepositoryOpen {
        let request = Request::Open {
            path: path.to_path_buf(),
        };
        let unusable = |problem: String| RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem,
        };
        match self.call_reporting(alias, request, setup) {
            // The peer's reasons are shown, and its paths are saved: keep what
            // it sends within what the stores keep.
            Ok(Answer::Open(RepositoryOpen::Unusable { problem, .. })) => {
                unusable(bounded_problem(problem))
            }
            Ok(Answer::Open(opened)) => opened,
            Ok(other) => unusable(unexpected(alias, other).message().to_owned()),
            Err(problem) => unusable(problem.message().to_owned()),
        }
    }

    /// `proofread_git::read_history_at` on `alias` with no ref hidden: the
    /// whole visible graph, or `target`'s own commits when one is named.
    ///
    /// [`Self::read_history_scoped`] is the read every reviewer's scope uses.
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

    /// `proofread_git::read_history_at` on `alias`, under the scope the
    /// reviewer chose: one inspected ref, or the visible graph with the refs
    /// they hid left out of its starting tips.
    ///
    /// The scope travels with every page, so the next page walks the same
    /// graph the first one did. `after` is the last commit of the previous
    /// page, as it is locally.
    pub fn read_history_scoped(
        &self,
        alias: &Alias,
        path: &Path,
        scope: HistoryScope<'_>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, Problem> {
        let mut hidden_names = Vec::new();
        let mut hidden_prefixes = Vec::new();
        let target = match scope {
            HistoryScope::Ref(name) => Some(name.to_owned()),
            HistoryScope::Visible { hidden } => {
                hidden_names = hidden.names().iter().cloned().collect();
                hidden_prefixes = hidden.prefixes().iter().cloned().collect();
                None
            }
        };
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

    /// `proofread_git::read_new_since` on `alias`.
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

    /// `proofread_git::read_commit_holding` on `alias`.
    ///
    /// One request names at most [`MAX_HOLDING_BRANCHES`] branches, each of
    /// which the helper walks the graph for, so a menu with more branches is
    /// asked in batches and their holders joined in the order it gave them.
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
            // A peer's answer is cut to what was asked, with the counts it
            // made up bounded before the menu shows them.
            let read = read
                .holders_among(batch)
                .with_counts_at_most(MAX_HISTORY_TOTAL);
            holding = Some(match holding {
                Some(first) => first.with_holders_from(read),
                None => read,
            });
        }
        // The batches are never empty: a read with no branch asks once.
        holding.ok_or_else(|| {
            Problem::new("The helper was never asked which branches hold the commit.")
        })
    }

    /// `proofread_git::commits_between` on `alias`.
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

    /// `proofread_git::read_navigation` on `alias`.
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

    /// `proofread_git::describe_commit` on `alias`.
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

    /// `proofread_git::read_commit_based` on `alias`. Content past the
    /// helper's budget arrives unloaded.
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

    /// `proofread_git::read_file_history_after` on `alias` (`after: None` is
    /// `read_file_history`).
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

    /// `proofread_git::check_branch_tips` on `alias`.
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

    /// `proofread_git::read_branch_comparison` on `alias`. Content past the
    /// helper's budget arrives unloaded.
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

    /// `proofread_git::read_remotes` on `alias`, or why the host could not
    /// be asked: a host that fails is not a repository without remotes.
    pub fn read_remotes(&self, alias: &Alias, path: &Path) -> Result<Vec<RemoteAddress>, Problem> {
        let request = Request::ReadRemotes {
            path: path.to_path_buf(),
        };
        match self.call(alias, request)? {
            Answer::Remotes(remotes) => Ok(remotes),
            other => Err(unexpected(alias, other)),
        }
    }

    /// One side of one file of a review, which the review's own answer left
    /// unloaded because it was past the helper's budget. With the side's
    /// `blob`, as the review stated it, the helper reads that object alone.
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

    /// Ask `request` of `alias`. A connection that was open before the read
    /// began may have dropped since without anyone noticing; when it turns out
    /// lost, the read is asked once more on a new one.
    fn call(&self, alias: &Alias, request: Request) -> Result<Answer, Problem> {
        self.call_reporting(alias, request, &Setup::quiet())
    }

    /// [`Self::call`], telling `setup` when connecting sets the host up.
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
}

/// A problem text a peer sent, cut to what a refusal keeps.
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

/// The problem for an answer of the wrong kind, or a refusal.
fn unexpected(alias: &Alias, answer: Answer) -> Problem {
    match answer {
        Answer::Refused(reason) => Problem::new(reason),
        _ => Problem::new(format!("The helper on {alias} answered another question.")),
    }
}
