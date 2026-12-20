use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{AppContext as _, AsyncApp, Context, EventEmitter, Task};
use proofread_comparison::{BranchComparison, Comparison, PinnedRevision};
use proofread_git::{
    BranchRequest, CheckoutOutcome, CheckoutRequest, CommitDescription, CommitReview,
    ComparisonBase, FetchOutcome, HISTORY_PAGE_SIZE, HeadState, HiddenRefs, HistoryEntry,
    HistoryScope, NavigationCatalog, RefKind, RefTip, RepositoryId, RepositoryOpen,
    RepositorySummary,
};
use proofread_repository_session::{
    CheckoutChoice, CheckoutOperation, Close, HandedOff, KnownRepository, Reopened,
    RepositorySession, WriteFinished,
};
use proofread_review::{ComparisonId, ComparisonTools};

use proofread_remote_client::{Alias, RemoteHosts};
use proofread_ui_reader::presentation::ComparisonPresentation;

use crate::host::{RepositoryHost, RepositoryLocation};
use proofread_ui_repositories::graph::{GraphLanes, GraphRow};

pub(crate) mod uncommitted;

use uncommitted::{HistoryRow, Uncommitted, UncommittedRequest};

type Session = RepositorySession<RepositoryId, RepositorySummary>;
type CheckoutKey = proofread_repository_session::CheckoutKey<RepositoryId>;
type FreshReadback = proofread_repository_session::FreshReadback<RepositoryId, RepositorySummary>;
type RunningCheckout = proofread_repository_session::RunningCheckout<RepositoryId>;

fn checkout_key(summary: &RepositorySummary) -> CheckoutKey {
    CheckoutKey::new(summary.id().clone(), summary.workdir(), summary.path())
}

fn shown(state: &LocalRepositoryState) -> Option<(&RepositoryId, &Path)> {
    match state {
        LocalRepositoryState::Open { summary, .. } => Some((summary.id(), summary.path())),
        _ => None,
    }
}

#[derive(Clone)]
pub(crate) enum LocalRepositoryState {
    Closed,
    Opening {
        path: PathBuf,
    },
    Open {
        summary: Box<RepositorySummary>,
        /// The bounded history read so far, newest first.
        history: Vec<HistoryEntry>,
        graph: Vec<HistoryRow>,
        lanes: GraphLanes,
        ref_tips: Vec<RefTip>,
        has_more: bool,
        total: usize,
        problem: Option<String>,
    },
    Failed {
        path: PathBuf,
        problem: String,
    },
}

#[derive(Clone)]
struct PreviousContext {
    state: LocalRepositoryState,
    summary_version: u64,
    target: Option<String>,
    catalog: Option<NavigationCatalog>,
    catalog_problem: Option<String>,
}

type PreparedComparison = (CommitReview, ComparisonPresentation);

type PreparationFailure = (Option<Box<CommitDescription>>, String);

/// Which read a result answers: the repository generation it was started in,
/// the visit of the review that asked, and the request's own number.
type ReadId = (u64, u64, u64);

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) enum HeldRead {
    Commit {
        read: ReadId,
        request: PreparingCommit,
    },
    Branch {
        read: ReadId,
        request: BranchRequest,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparingCommit {
    commit: ComparisonId,
    base: ComparisonBase,
}

impl PreparingCommit {
    pub(crate) fn commit(&self) -> &ComparisonId {
        &self.commit
    }

    pub(crate) fn base(&self) -> &ComparisonBase {
        &self.base
    }
}

#[derive(Clone)]
pub(crate) enum LocalGitEvent {
    RepositoryChanged,
    Prepared {
        commit: ComparisonId,
        base: ComparisonBase,
        review: Box<CommitReview>,
        presentation: Box<ComparisonPresentation>,
    },
    PreparationFailed {
        commit: ComparisonId,
        base: ComparisonBase,
        description: Option<Box<CommitDescription>>,
        message: String,
    },
    BranchPrepared {
        request: BranchRequest,
        review: Box<BranchComparison>,
        presentation: Box<ComparisonPresentation>,
    },
    BranchPreparationFailed {
        request: BranchRequest,
        message: String,
    },
    UncommittedCounted,
    UncommittedPrepared {
        request: UncommittedRequest,
        prepared: Result<
            (
                Box<proofread_git::UncommittedReview>,
                Box<ComparisonPresentation>,
            ),
            String,
        >,
    },
    CheckoutStatusChanged,
    CheckoutSettled,
    CheckoutFinished,
    FetchStatusChanged,
    FetchFinished,
    TipsChecked {
        base: PinnedRevision,
        head: PinnedRevision,
        result: Result<proofread_git::BranchTips, String>,
    },
}

struct RunningFetch {
    repository: RepositoryId,
    path: PathBuf,
    remote: Option<String>,
    cancel: Arc<AtomicBool>,
}

impl Drop for RunningFetch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct FetchNotice {
    repository: RepositoryId,
    path: PathBuf,
    message: String,
    is_error: bool,
}

pub(crate) struct LocalGit {
    state: LocalRepositoryState,
    session: Session,
    preparing: Option<(ReadId, PreparingCommit)>,
    reads: u64,
    /// The full name of the ref whose history is being inspected, or `None` for
    /// the workspace's default history (every available tip).
    target: Option<String>,
    catalog: Option<NavigationCatalog>,
    catalog_problem: Option<String>,
    /// The catalog describes a repository and its checkouts, not the ref scope
    /// being inspected, so it is validated against this identity rather than
    /// against the per-request generation.
    catalog_context: Option<String>,
    notice: Option<String>,
    tools: Arc<ComparisonTools>,
    /// It is not cleared by a new browsing request: an operation that already
    /// started writing keeps its task until it finishes.
    checkout_task: Option<Task<()>>,
    fetch: Option<RunningFetch>,
    fetch_task: Option<Task<()>>,
    fetch_notice: Option<FetchNotice>,
    /// It is deliberately outside the request generation: a newer browse read
    /// may supersede its rows, but the checkout's actual `HEAD` is a fact that
    /// still has to reach the workspace.
    refresh_task: Option<Task<()>>,
    open_task: Option<Task<()>>,
    page_in_flight: bool,
    history_task: Option<Task<()>>,
    commit_task: Option<Task<()>>,
    preparing_branch: Option<(ReadId, BranchRequest)>,
    branch_task: Option<Task<()>>,
    tips_task: Option<Task<()>>,
    catalog_task: Option<Task<()>>,
    uncommitted: Uncommitted,
    host: RepositoryHost,
    location: Option<RepositoryLocation>,
    remote_hosts: Arc<RemoteHosts>,
    setting_up: bool,
    /// The refs hidden from each repository's graph, by repository identity:
    /// full ref names, absent when every tip is walked.
    eyes: BTreeMap<String, HiddenRefs>,
    /// Bumped whenever the visible tips change, so a page read for the
    /// previous set is dropped instead of appended to the new graph.
    eye_epoch: u64,
    eyes_pruned: bool,
    #[cfg(test)]
    hold_reads: usize,
    #[cfg(test)]
    held: Vec<HeldRead>,
}

static NONE_HIDDEN: HiddenRefs = HiddenRefs::new();

impl LocalGit {
    #[cfg(test)]
    pub(crate) fn new(tools: Arc<ComparisonTools>, cx: &mut Context<Self>) -> Self {
        let remote_hosts = Arc::new(RemoteHosts::new(crate::ssh_connector()));
        Self::with_remote_hosts(tools, remote_hosts, cx)
    }

    pub(crate) fn with_remote_hosts(
        tools: Arc<ComparisonTools>,
        remote_hosts: Arc<RemoteHosts>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            state: LocalRepositoryState::Closed,
            session: Session::new(),
            preparing: None,
            reads: 0,
            target: None,
            catalog: None,
            catalog_problem: None,
            catalog_context: None,
            notice: None,
            tools,
            checkout_task: None,
            fetch: None,
            fetch_task: None,
            fetch_notice: None,
            refresh_task: None,
            open_task: None,
            page_in_flight: false,
            history_task: None,
            commit_task: None,
            preparing_branch: None,
            branch_task: None,
            tips_task: None,
            catalog_task: None,
            uncommitted: Uncommitted::default(),
            setting_up: false,
            host: RepositoryHost::Local,
            location: None,
            remote_hosts,
            eyes: BTreeMap::new(),
            eye_epoch: 0,
            eyes_pruned: false,
            #[cfg(test)]
            hold_reads: 0,
            #[cfg(test)]
            held: Vec::new(),
        }
    }

    fn next_read(&mut self, generation: u64, visit: u64) -> ReadId {
        self.reads = self.reads.wrapping_add(1);
        (generation, visit, self.reads)
    }

    #[cfg(test)]
    fn hold_read(&mut self, _read: ReadId, held: HeldRead) -> bool {
        if self.hold_reads == 0 {
            return false;
        }
        self.hold_reads -= 1;
        self.held.push(held);
        true
    }

    #[cfg(test)]
    pub(crate) fn hold_next_reads(&mut self, count: usize) {
        self.hold_reads = count;
    }

    #[cfg(test)]
    pub(crate) fn held_reads(&self) -> usize {
        self.held.len()
    }

    #[cfg(test)]
    pub(crate) fn preparing_branch(&self) -> Option<&BranchRequest> {
        self.preparing_branch.as_ref().map(|(_, request)| request)
    }

    #[cfg(test)]
    pub(crate) fn deliver_held_failure(
        &mut self,
        index: usize,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        let held = self.held.remove(index);
        match held {
            HeldRead::Commit { read, request } => {
                self.finish_commit(read, request, Err((None, message.to_owned())), cx)
            }
            HeldRead::Branch { read, request } => {
                self.finish_branch(read, request, Err(message.to_owned()), cx)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn deliver_held_branch_completion(&mut self, index: usize, cx: &mut Context<Self>) {
        let HeldRead::Branch { read, request } = self.held.remove(index) else {
            panic!("the held read is not a branch comparison");
        };
        let path = self
            .summary()
            .map(|summary| summary.path().to_path_buf())
            .expect("a repository is open for the held read");
        let tools = Arc::clone(&self.tools);
        let prepared = self
            .host
            .read_branch_comparison(&path, &request)
            .map_err(|problem| problem.message().to_owned())
            .and_then(|review| {
                ComparisonPresentation::prepare(review.comparison(), &tools)
                    .map(|presentation| (review, presentation))
            });
        self.finish_branch(read, request, prepared, cx);
    }

    pub(crate) fn host(&self) -> &RepositoryHost {
        &self.host
    }

    pub(crate) fn unsettled_location(&self) -> Option<&RepositoryLocation> {
        match self.state {
            LocalRepositoryState::Opening { .. } | LocalRepositoryState::Failed { .. } => {
                self.location.as_ref()
            }
            LocalRepositoryState::Closed | LocalRepositoryState::Open { .. } => None,
        }
    }

    pub(crate) fn retry_open(&mut self, cx: &mut Context<Self>) {
        if let LocalRepositoryState::Failed { .. } = self.state
            && let Some(location) = self.location.clone()
        {
            self.open_location(location, cx);
        }
    }

    pub(crate) fn host_of(&self, location: &RepositoryLocation) -> RepositoryHost {
        RepositoryHost::of(location, &self.remote_hosts)
    }

    pub(crate) fn seed_eyes(&mut self, saved: impl IntoIterator<Item = (String, HiddenRefs)>) {
        for (repository, hidden) in saved {
            if !hidden.is_empty() {
                self.eyes.insert(repository, hidden);
            }
        }
    }

    pub(crate) fn hidden_in(&self, repository: &str) -> &HiddenRefs {
        self.eyes.get(repository).unwrap_or(&NONE_HIDDEN)
    }

    pub(crate) fn hidden_refs(&self) -> &HiddenRefs {
        self.summary().map_or(&NONE_HIDDEN, |summary| {
            self.hidden_in(summary.id().as_str())
        })
    }

    pub(crate) fn take_eyes_pruned(&mut self) -> bool {
        std::mem::take(&mut self.eyes_pruned)
    }

    pub(crate) fn set_hidden_refs(&mut self, hidden: HiddenRefs, cx: &mut Context<Self>) {
        let Some(repository) = self
            .summary()
            .map(|summary| summary.id().as_str().to_owned())
        else {
            return;
        };
        if self.hidden_in(&repository) == &hidden {
            return;
        }
        if hidden.is_empty() {
            self.eyes.remove(&repository);
        } else {
            self.eyes.insert(repository, hidden);
        }
        if self.target.is_some() {
            cx.notify();
            return;
        }
        self.read_history_again(cx);
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
    }

    fn read_history_again(&mut self, cx: &mut Context<Self>) {
        self.eye_epoch += 1;
        self.history_task = None;
        self.page_in_flight = false;
        if let LocalRepositoryState::Open {
            history,
            graph,
            lanes,
            has_more,
            total,
            problem,
            ..
        } = &mut self.state
        {
            history.clear();
            graph.clear();
            *lanes = GraphLanes::new();
            *has_more = true;
            *total = 0;
            *problem = None;
        }
        self.load_more(cx);
    }

    pub(crate) fn state(&self) -> &LocalRepositoryState {
        &self.state
    }

    pub(crate) fn preparing(&self) -> Option<&PreparingCommit> {
        self.preparing.as_ref().map(|(_, requested)| requested)
    }

    pub(crate) fn summary(&self) -> Option<&RepositorySummary> {
        match &self.state {
            LocalRepositoryState::Open { summary, .. } => Some(summary.as_ref()),
            _ => None,
        }
    }

    /// The checkout can be unborn while the repository still holds history: an
    /// orphaned `HEAD` names a branch that does not exist, and the local
    /// branches and cached remote-tracking refs remain readable.
    pub(crate) fn is_unborn(&self) -> bool {
        matches!(
            self.summary().map(RepositorySummary::head),
            Some(HeadState::Unborn { .. })
        )
    }

    #[cfg(test)]
    pub(crate) fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_location(RepositoryLocation::Local(path), cx);
    }

    pub(crate) fn open_location(&mut self, location: RepositoryLocation, cx: &mut Context<Self>) {
        let host = self.host_of(&location);
        let path = location.path().to_path_buf();
        self.host = host.clone();
        self.location = Some(location);
        self.begin_navigation(cx);
        self.begin_request();
        self.cancel_catalog();
        let generation = self.session.generation();
        let summary_version = self.session.summary_version();
        self.state = LocalRepositoryState::Opening { path: path.clone() };
        self.setting_up = false;
        self.target = None;
        self.catalog = None;
        self.catalog_problem = None;
        self.notice = None;
        self.fetch_notice = None;
        self.session.clear_checkout_notice();
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        if host.is_remote() {
            self.open_task = Some(cx.spawn(async move |this, cx| {
                let opened = host
                    .open_on_thread(path, || {
                        this.update(cx, |this, cx| {
                            this.setting_up = true;
                            cx.notify();
                        })
                        .is_ok()
                    })
                    .await;
                let Some(opened) = opened else { return };
                this.update(cx, |this, cx| {
                    this.setting_up = false;
                    this.finish_open(generation, summary_version, opened, None, cx)
                })
                .ok();
            }));
            return;
        }
        self.open_task = Some(cx.spawn(async move |this, cx| {
            let opened = cx.background_spawn(async move { host.open(&path) }).await;
            this.update(cx, |this, cx| {
                this.finish_open(generation, summary_version, opened, None, cx)
            })
            .ok();
        }));
    }

    pub(crate) fn setting_up(&self) -> Option<&Alias> {
        match self.state {
            LocalRepositoryState::Opening { .. } if self.setting_up => self.host.alias(),
            _ => None,
        }
    }

    pub(crate) fn switch_worktree(
        &mut self,
        path: PathBuf,
        summary_name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(summary) = self.summary().cloned() else {
            self.notice =
                Some("Open a repository before choosing one of its worktrees.".to_owned());
            cx.notify();
            return;
        };
        if summary.path() == path {
            return;
        }
        let expected = summary.id().clone();
        let previous = self.previous_context();
        self.begin_navigation(cx);
        self.begin_request();
        self.cancel_catalog();
        let generation = self.session.generation();
        let summary_version = self.session.summary_version();
        self.notice = None;
        cx.notify();
        let host = self.host.clone();
        self.open_task = Some(cx.spawn(async move |this, cx| {
            let opened = cx.background_spawn(async move { host.open(&path) }).await;
            this.update(cx, |this, cx| {
                this.finish_open(
                    generation,
                    summary_version,
                    opened,
                    Some((summary_name, expected, previous)),
                    cx,
                )
            })
            .ok();
        }));
    }

    pub(crate) fn inspect_ref(
        &mut self,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let LocalRepositoryState::Open { summary, .. } = &self.state else {
            return Err("No commits are available to inspect a ref in.".to_owned());
        };
        // Confirming the default history while it is already the scope is not a
        // context change: it must not cancel a catalog read that is still in
        // flight (or any other work) just because the same row was chosen.
        if target.is_none() && self.target.is_none() && !self.history_entries().is_empty() {
            return Ok(());
        }
        let path = summary.path().to_path_buf();
        let previous = self.previous_context();
        self.begin_navigation(cx);
        self.begin_request();
        let generation = self.session.generation();
        self.target = target.clone();
        self.notice = None;
        if let LocalRepositoryState::Open {
            history,
            graph,
            lanes,
            ref_tips,
            has_more,
            total,
            problem,
            ..
        } = &mut self.state
        {
            history.clear();
            graph.clear();
            *lanes = proofread_ui_repositories::graph::GraphLanes::new();
            ref_tips.clear();
            *has_more = true;
            *total = 0;
            *problem = None;
        }
        self.ensure_catalog(cx);
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        let requested = target.clone();
        let finished = requested.clone();
        let hidden = self.hidden_refs().clone();
        self.page_in_flight = true;
        let host = self.host.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    read_page(
                        &host,
                        &path,
                        requested.as_deref(),
                        &hidden,
                        None,
                        HISTORY_PAGE_SIZE,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_inspect(generation, finished, previous, page, cx)
            })
            .ok();
        }));
        Ok(())
    }

    pub(crate) fn checkout(&mut self, tip: &RefTip, cx: &mut Context<Self>) -> Result<(), String> {
        if self.host.is_remote() {
            return Err(self.refuse_remote_checkout(cx));
        }
        let summary = self.summary().cloned();
        let choice = summary.as_ref().map(|summary| CheckoutChoice {
            display: tip.display(),
            local_branch: tip.kind() == RefKind::LocalBranch
                && tip.name().starts_with("refs/heads/"),
            checked_out_here: matches!(
                summary.head(),
                HeadState::Branch { name } if format!("refs/heads/{name}") == tip.name()
            ),
        });
        let refusal = self.session.checkout_refusal(choice.as_ref());
        // The session refuses whenever no repository is open.
        let Some(summary) = summary.filter(|_| refusal.is_none()) else {
            return Err(self.refuse(refusal.unwrap_or_default(), cx));
        };
        let request = CheckoutRequest::new(
            summary.path().to_path_buf(),
            summary.id().clone(),
            summary.head().clone(),
            summary.head_oid().map(str::to_owned),
            tip.name().to_owned(),
            tip.oid().to_owned(),
        );
        self.session.begin_checkout(
            tip.display(),
            summary.id().clone(),
            checkout_key(&summary),
            summary.path().to_path_buf(),
        );
        cx.emit(LocalGitEvent::CheckoutStatusChanged);
        cx.notify();
        self.checkout_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { proofread_git::checkout_branch(request) })
                .await;
            this.update(cx, |this, cx| this.finish_checkout(outcome, cx))
                .ok();
        }));
        Ok(())
    }

    pub(crate) fn refuse_remote_checkout(&mut self, cx: &mut Context<Self>) -> String {
        self.refuse(crate::host::CHECKOUT_NOT_REMOTE.to_owned(), cx)
    }

    fn refuse(&mut self, reason: String, cx: &mut Context<Self>) -> String {
        self.session.record_refusal(&reason, shown(&self.state));
        cx.emit(LocalGitEvent::CheckoutStatusChanged);
        cx.notify();
        reason
    }

    pub(crate) fn checkout_in_flight(&self) -> bool {
        self.session.checkout_in_flight()
    }

    pub(crate) fn checkout_branch(&self) -> Option<&str> {
        self.session.checkout_branch(shown(&self.state))
    }

    pub(crate) fn checkout_notice(&self) -> Option<&str> {
        self.session.checkout_notice(shown(&self.state))
    }

    pub(crate) fn fetch(
        &mut self,
        remote: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(summary) = self.summary().cloned() else {
            return Err("Open a repository before fetching.".to_owned());
        };
        if self.fetch.is_some() {
            return Err("A fetch is already running.".to_owned());
        }
        let repository = summary.id().clone();
        let path = summary.path().to_path_buf();
        let expected = (!self.host.is_remote()).then(|| repository.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.fetch_notice = None;
        self.fetch = Some(RunningFetch {
            repository: repository.clone(),
            path: path.clone(),
            remote: remote.clone(),
            cancel: Arc::clone(&cancel),
        });
        cx.emit(LocalGitEvent::FetchStatusChanged);
        cx.notify();
        let host = self.host.clone();
        let fetched_path = path.clone();
        self.fetch_task = Some(cx.spawn(async move |this, cx| {
            let outcome = host
                .fetch_on_thread(fetched_path, expected, remote, cancel)
                .await;
            this.update(cx, |this, cx| {
                this.finish_fetch(repository, path, outcome, cx)
            })
            .ok();
        }));
        Ok(())
    }

    pub(crate) fn cancel_fetch(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = &self.fetch {
            running.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    pub(crate) fn fetch_in_flight(&self) -> bool {
        self.fetch.is_some()
    }

    pub(crate) fn fetching_remote(&self) -> Option<Option<&str>> {
        let running = self.fetch.as_ref()?;
        self.shows_checkout(&running.repository, &running.path)
            .then_some(running.remote.as_deref())
    }

    pub(crate) fn fetch_notice(&self) -> Option<(&str, bool)> {
        let notice = self.fetch_notice.as_ref()?;
        self.shows_checkout(&notice.repository, &notice.path)
            .then_some((notice.message.as_str(), notice.is_error))
    }

    pub(crate) fn clear_fetch_notice(&mut self, cx: &mut Context<Self>) {
        if self.fetch_notice.take().is_some() {
            cx.emit(LocalGitEvent::FetchStatusChanged);
            cx.notify();
        }
    }

    fn finish_fetch(
        &mut self,
        repository: RepositoryId,
        path: PathBuf,
        outcome: FetchOutcome,
        cx: &mut Context<Self>,
    ) {
        self.fetch = None;
        self.fetch_task = None;
        if self.shows_checkout(&repository, &path) {
            let (message, is_error) = outcome.notice();
            self.fetch_notice = Some(FetchNotice {
                repository,
                path,
                message,
                is_error,
            });
            let changed = outcome.changed();
            if matches!(outcome, FetchOutcome::Fetched(_)) || changed {
                self.read_history_again(cx);
                self.cancel_catalog();
                self.load_catalog(cx);
                cx.emit(LocalGitEvent::FetchFinished);
            }
        }
        cx.emit(LocalGitEvent::FetchStatusChanged);
        cx.notify();
    }

    fn shows_checkout(&self, repository: &RepositoryId, path: &Path) -> bool {
        shown(&self.state)
            .is_some_and(|(shown, shown_path)| shown == repository && shown_path == path)
    }

    /// Emitted unconditionally: the caller may be recording that the checkout is
    /// not the one on screen, or that it could not be read at all. A deferred
    /// normal close is waiting for this answer, not for a displayed status line.
    fn settle_owned_checkout(&mut self, operation: CheckoutOperation, cx: &mut Context<Self>) {
        if self.session.settle(operation) {
            cx.emit(LocalGitEvent::CheckoutSettled);
        }
    }

    pub(crate) fn close_blocked_by_owned_operation(&mut self, cx: &mut Context<Self>) -> bool {
        match self
            .session
            .close_blocked_by_owned_operation(shown(&self.state))
        {
            Close::Allowed => false,
            Close::Deferred => true,
            Close::DeferredWithNotice => {
                cx.emit(LocalGitEvent::CheckoutStatusChanged);
                cx.notify();
                true
            }
        }
    }

    fn finish_checkout(&mut self, outcome: CheckoutOutcome, cx: &mut Context<Self>) {
        let occupied = match &outcome {
            CheckoutOutcome::Occupied { path, name, .. } => Some((path.clone(), name.clone())),
            _ => None,
        };
        let finished =
            self.session
                .finish_write(occupied, outcome.explanation(), shown(&self.state));
        match finished {
            WriteFinished::Stale => {}
            WriteFinished::HandOff(handoff) => {
                self.checkout_task = None;
                let before = self.session.generation();
                self.switch_worktree(handoff.owner().to_path_buf(), handoff.name().to_owned(), cx);
                let generation = self.session.generation();
                match self
                    .session
                    .hand_off(handoff, generation != before, generation)
                {
                    HandedOff::Opening => {}
                    HandedOff::Answered { settled } => {
                        if settled {
                            cx.emit(LocalGitEvent::CheckoutSettled);
                        }
                    }
                }
                cx.emit(LocalGitEvent::CheckoutStatusChanged);
            }
            WriteFinished::Answered { settled } => {
                self.checkout_task = None;
                if settled {
                    cx.emit(LocalGitEvent::CheckoutSettled);
                }
                cx.emit(LocalGitEvent::CheckoutStatusChanged);
            }
            WriteFinished::ReadBack(written) => {
                self.checkout_task = None;
                // Success or failure, the checkout's own state is read back and
                // recorded, unconditionally: the record is this write's own
                // truth and it is what makes a stale landing read adopt the new
                // branch.
                self.refresh_checkout(written, cx);
                cx.emit(LocalGitEvent::CheckoutStatusChanged);
            }
        }
    }

    /// A read can outlive the write it overlapped: it captured the checkout's
    /// `HEAD` before the write published the new branch.
    fn adopt_summary(&mut self, started: u64, state: &mut LocalRepositoryState) {
        let LocalRepositoryState::Open { summary, .. } = state else {
            return;
        };
        match self.session.adopt(started, &checkout_key(summary)) {
            Some(FreshReadback::Summary { summary: fresh, .. }) => **summary = fresh,
            Some(FreshReadback::Unavailable { path, problem, .. }) => {
                // The checkout the write found unreadable is this one, and this
                // read is older than that finding: it may not present a healthy
                // branch or a comparison for a state that is not known to exist.
                *state = LocalRepositoryState::Failed { path, problem };
            }
            None => {}
        }
    }

    fn refresh_checkout(&mut self, written: RunningCheckout, cx: &mut Context<Self>) {
        // The checkout the write belongs to, never the one on screen: the truth
        // must be recorded even when the workspace is showing an `Opening` state
        // with no summary yet, or another repository entirely.
        let path = written.path().to_path_buf();
        let scope = self.target.clone();
        let hidden = self.hidden_in(written.repository().as_str()).clone();
        let epoch = self.eye_epoch;
        // A write's truth may never cancel a request the reviewer made after
        // asking for it.
        let announce = self.session.read_back_supersedes(&written);
        if announce {
            self.begin_request();
        }
        let generation = self.session.generation();
        let repository = written.repository().clone();
        let written_key = written.checkout().clone();
        let written_path = written.path().to_path_buf();
        let operation = self.session.pending_operation();
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (opened, page) = cx
                .background_spawn(async move {
                    let opened = proofread_git::open(&path);
                    let page = match &opened {
                        RepositoryOpen::Ready(_) | RepositoryOpen::Unborn(_) => Some(read_page(
                            // A checkout is written on this machine only, so
                            // the refresh it triggers reads this machine.
                            &RepositoryHost::Local,
                            &path,
                            scope.as_deref(),
                            &hidden,
                            None,
                            HISTORY_PAGE_SIZE,
                        )),
                        _ => None,
                    };
                    (opened, page)
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_refresh(
                    generation,
                    epoch,
                    announce,
                    repository,
                    written_key,
                    written_path,
                    opened,
                    page,
                    cx,
                );
                if let Some(operation) = operation {
                    this.settle_owned_checkout(operation, cx);
                }
            })
            .ok();
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_refresh(
        &mut self,
        generation: u64,
        epoch: u64,
        announce: bool,
        repository: RepositoryId,
        checkout: CheckoutKey,
        path: PathBuf,
        opened: RepositoryOpen,
        page: Option<Result<proofread_git::HistoryPage, proofread_git::Problem>>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_task = None;
        // The write's own read is recorded before any question of display, so a
        // later landing read of an older state cannot revive a branch that is
        // no longer known to exist.
        let reopened = match opened {
            RepositoryOpen::Ready(summary) | RepositoryOpen::Unborn(summary) => {
                Reopened::Readable {
                    checkout: checkout_key(&summary),
                    path: summary.path().to_path_buf(),
                    summary,
                }
            }
            RepositoryOpen::Unusable { path, problem } => Reopened::Unusable { path, problem },
            _ => return,
        };
        let readback = self.session.record_read_back(&checkout, reopened);
        let (summary, unavailable) = match readback {
            FreshReadback::Summary { summary, .. } => (Some(summary), None),
            FreshReadback::Unavailable { path, problem, .. } => (None, Some((path, problem))),
        };
        let Some(summary) = summary else {
            if self.shows_checkout(&repository, &path)
                && let Some((path, problem)) = unavailable
            {
                self.state = LocalRepositoryState::Failed { path, problem };
                self.target = None;
                self.catalog = None;
                self.catalog_problem = None;
                self.notice = None;
                cx.emit(LocalGitEvent::CheckoutFinished);
                cx.emit(LocalGitEvent::RepositoryChanged);
            }
            cx.emit(LocalGitEvent::CheckoutStatusChanged);
            cx.notify();
            return;
        };
        if !self.shows_checkout(&repository, &path) {
            cx.emit(LocalGitEvent::CheckoutStatusChanged);
            cx.notify();
            return;
        }
        if !self.session.is_current(generation) {
            // A newer read owns the rows now. The branch fact is still this
            // write's, so only it is applied.
            if let LocalRepositoryState::Open { summary: shown, .. } = &mut self.state {
                **shown = summary;
            }
            cx.emit(LocalGitEvent::CheckoutStatusChanged);
            cx.notify();
            return;
        }
        if let Some(Ok(page)) = &page {
            self.forget_missing_hidden_refs(page.ref_tips());
        }
        let standing = self.standing();
        let (history, graph, lanes, ref_tips, has_more, total, problem) = match page {
            Some(Ok(page)) => {
                let mut history = Vec::new();
                let mut graph = Vec::new();
                let mut lanes = first_lanes(
                    &summary,
                    page.ref_tips(),
                    self.target.as_deref(),
                    self.hidden_in(summary.id().as_str()),
                );
                uncommitted::append(
                    &mut history,
                    &mut graph,
                    &mut lanes,
                    page.entries(),
                    &standing,
                );
                (
                    history,
                    graph,
                    lanes,
                    page.ref_tips().to_vec(),
                    page.has_more(),
                    page.total(),
                    None,
                )
            }
            Some(Err(failure)) => (
                Vec::new(),
                Vec::new(),
                GraphLanes::new(),
                Vec::new(),
                false,
                0,
                Some(failure.message().to_owned()),
            ),
            None => (
                Vec::new(),
                Vec::new(),
                GraphLanes::new(),
                Vec::new(),
                false,
                0,
                None,
            ),
        };
        self.state = LocalRepositoryState::Open {
            summary: Box::new(summary),
            history,
            graph,
            lanes,
            ref_tips,
            has_more,
            total,
            problem,
        };
        if epoch != self.eye_epoch && self.target.is_none() {
            self.read_history_again(cx);
        }
        // The checkout list describes this checkout's own `HEAD` too, so it is
        // re-read rather than left describing the branch that was checked out
        // before.
        self.cancel_catalog();
        if announce {
            cx.emit(LocalGitEvent::CheckoutFinished);
        }
        cx.emit(LocalGitEvent::RepositoryChanged);
        self.load_catalog(cx);
        cx.notify();
    }

    fn begin_navigation(&mut self, cx: &mut Context<Self>) {
        self.fetch_notice = None;
        if self.session.begin_navigation() {
            cx.emit(LocalGitEvent::CheckoutSettled);
        }
    }

    /// A cancelled page task will never report, so the page guard is cleared
    /// here: leaving it set would refuse the next page for ever.
    fn begin_request(&mut self) {
        self.session.begin_request();
        self.preparing = None;
        self.commit_task = None;
        self.uncommitted.cancel();
        self.preparing_branch = None;
        self.branch_task = None;
        self.history_task = None;
        // Catalog reads are owned by the repository/checkout, not by a ref
        // scope, so they survive a scope change (see `catalog_context`).
        self.page_in_flight = false;
    }

    fn previous_context(&self) -> PreviousContext {
        PreviousContext {
            state: self.state.clone(),
            summary_version: self.session.summary_version(),
            target: self.target.clone(),
            catalog: self.catalog.clone(),
            catalog_problem: self.catalog_problem.clone(),
        }
    }

    fn restore(&mut self, previous: PreviousContext) {
        let mut state = previous.state;
        self.adopt_summary(previous.summary_version, &mut state);
        self.state = state;
        self.target = previous.target;
        self.catalog = previous.catalog;
        self.catalog_problem = previous.catalog_problem;
        self.page_in_flight = false;
        self.history_task = None;
    }

    pub(crate) fn context_key(&self) -> Option<String> {
        match &self.state {
            LocalRepositoryState::Closed => None,
            LocalRepositoryState::Opening { path } => Some(format!("opening:{}", path.display())),
            LocalRepositoryState::Open { summary, .. } => Some(format!(
                "{}|{}|{}",
                summary.id(),
                summary.path().display(),
                self.target.as_deref().unwrap_or("HEAD")
            )),
            LocalRepositoryState::Failed { path, .. } => Some(format!("failed:{}", path.display())),
        }
    }

    pub(crate) fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    pub(crate) fn catalog(&self) -> Option<&NavigationCatalog> {
        self.catalog.as_ref()
    }

    pub(crate) fn catalog_problem(&self) -> Option<&str> {
        self.catalog_problem.as_deref()
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(crate) fn repositories(&self) -> &[KnownRepository] {
        self.session.repositories()
    }

    pub(crate) fn seed_repositories(&mut self, entries: impl IntoIterator<Item = KnownRepository>) {
        self.session.seed_repositories(entries);
    }

    pub(crate) fn leave(&mut self, cx: &mut Context<Self>) {
        self.preparing = None;
        self.commit_task = None;
        self.uncommitted.cancel();
        self.preparing_branch = None;
        self.branch_task = None;
        cx.notify();
    }

    pub(crate) fn cancel_commit(&mut self) {
        self.preparing = None;
        self.commit_task = None;
        self.uncommitted.cancel();
    }

    pub(crate) fn cancel_branch(&mut self) {
        self.preparing_branch = None;
        self.branch_task = None;
    }

    pub(crate) fn request_branch(
        &mut self,
        request: BranchRequest,
        visit: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            self.cancel_branch();
            return Err("No repository is open, so the branches cannot be compared.".to_owned());
        };
        let generation = self.session.generation();
        let read = self.next_read(generation, visit);
        let tools = Arc::clone(&self.tools);
        let requested = request.clone();
        self.preparing_branch = Some((read, request.clone()));
        #[cfg(test)]
        if self.hold_read(
            read,
            HeldRead::Branch {
                read,
                request: request.clone(),
            },
        ) {
            return Ok(());
        }
        let host = self.host.clone();
        self.branch_task = Some(cx.spawn(async move |this, cx| {
            let review = cx
                .background_spawn(async move {
                    host.read_branch_comparison(&path, &request)
                        .map_err(|problem| problem.message().to_owned())
                })
                .await;
            let prepared = match review {
                Ok(review) => present(review, BranchComparison::comparison, tools, cx).await,
                Err(message) => Err(message),
            };
            this.update(cx, |this, cx| {
                this.finish_branch(read, requested, prepared, cx)
            })
            .ok();
        }));
        Ok(())
    }

    pub(crate) fn check_tips(
        &mut self,
        base: PinnedRevision,
        head: PinnedRevision,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            return Err("No repository is open, so the branches cannot be looked up.".to_owned());
        };
        let generation = self.session.generation();
        let (asked_base, asked_head) = (base.clone(), head.clone());
        let host = self.host.clone();
        self.tips_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    host.check_branch_tips(&path, &base, &head)
                        .map_err(|problem| problem.message().to_owned())
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.session.is_current(generation) {
                    return;
                }
                cx.emit(LocalGitEvent::TipsChecked {
                    base: asked_base,
                    head: asked_head,
                    result,
                });
            })
            .ok();
        }));
        Ok(())
    }

    fn finish_branch(
        &mut self,
        read: ReadId,
        requested: BranchRequest,
        prepared: Result<(BranchComparison, ComparisonPresentation), String>,
        cx: &mut Context<Self>,
    ) {
        if !self.session.is_current(read.0)
            || self.preparing_branch.as_ref() != Some(&(read, requested.clone()))
        {
            return;
        }
        self.preparing_branch = None;
        match prepared {
            Ok((review, presentation)) => cx.emit(LocalGitEvent::BranchPrepared {
                request: requested,
                review: Box::new(review),
                presentation: Box::new(presentation),
            }),
            Err(message) => cx.emit(LocalGitEvent::BranchPreparationFailed {
                request: requested,
                message,
            }),
        }
        cx.notify();
    }

    fn finish_open(
        &mut self,
        generation: u64,
        summary_version: u64,
        opened: RepositoryOpen,
        switching: Option<(String, RepositoryId, PreviousContext)>,
        cx: &mut Context<Self>,
    ) {
        let operation = self.session.handoff_for(generation);
        self.finish_open_state(generation, summary_version, opened, switching, cx);
        // Every open outcome has now committed/restored its context or rejected
        // its stale generation. It may release only its own handoff.
        if let Some(operation) = operation {
            self.settle_owned_checkout(operation, cx);
        }
    }

    fn finish_open_state(
        &mut self,
        generation: u64,
        summary_version: u64,
        opened: RepositoryOpen,
        switching: Option<(String, RepositoryId, PreviousContext)>,
        cx: &mut Context<Self>,
    ) {
        if !self.session.is_current(generation) {
            return;
        }
        if let RepositoryOpen::Unusable { path, problem } = opened {
            match switching {
                Some((name, _expected, previous)) => {
                    self.restore(previous);
                    self.notice = Some(format!(
                        "{name} could not be opened as a worktree: {problem}"
                    ));
                    self.page_in_flight = false;
                    self.history_task = None;
                    self.ensure_catalog(cx);
                    cx.emit(LocalGitEvent::RepositoryChanged);
                    cx.notify();
                }
                None => {
                    self.state = LocalRepositoryState::Failed { path, problem };
                    self.target = None;
                    self.catalog = None;
                    self.catalog_problem = None;
                    self.notice = None;
                    cx.emit(LocalGitEvent::RepositoryChanged);
                    cx.notify();
                }
            }
            return;
        }
        let mut state = match opened {
            RepositoryOpen::Ready(summary) => LocalRepositoryState::Open {
                summary: Box::new(summary),
                history: Vec::new(),
                graph: Vec::new(),
                lanes: GraphLanes::new(),
                ref_tips: Vec::new(),
                has_more: true,
                total: 0,
                problem: None,
            },
            RepositoryOpen::Unborn(summary) => LocalRepositoryState::Open {
                summary: Box::new(summary),
                history: Vec::new(),
                graph: Vec::new(),
                lanes: GraphLanes::new(),
                ref_tips: Vec::new(),
                has_more: true,
                total: 0,
                problem: None,
            },
            RepositoryOpen::Unusable { path, problem } => {
                LocalRepositoryState::Failed { path, problem }
            }
            _ => return,
        };
        self.adopt_summary(summary_version, &mut state);
        self.state = state;
        // The path can be replaced by an unrelated repository between the
        // catalog read and this open; committing it would silently move the
        // reviewer into that other repository.
        if let Some((name, expected, previous)) = switching
            && self
                .summary()
                .is_some_and(|summary| summary.id() != &expected)
        {
            self.restore(previous);
            self.notice = Some(format!(
                "{name} no longer belongs to the repository being reviewed. The current \
                 checkout is still shown."
            ));
            self.page_in_flight = false;
            self.history_task = None;
            self.ensure_catalog(cx);
            cx.emit(LocalGitEvent::RepositoryChanged);
            cx.notify();
            return;
        }
        self.target = None;
        self.catalog = None;
        self.catalog_problem = None;
        self.notice = None;
        self.remember_repository();
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        if matches!(self.state, LocalRepositoryState::Open { .. }) {
            self.load_more(cx);
        }
        // A catalog read still running was started for the checkout this one
        // replaced (a write that finished first starts one): it would be
        // dropped on arrival, and while it stood no read for this checkout
        // could start, leaving the sidebar at "Reading branches".
        self.cancel_catalog();
        self.load_catalog(cx);
    }

    fn remember_repository(&mut self) {
        let Some(summary) = self.summary() else {
            return;
        };
        let entry = KnownRepository::new(
            summary.id().as_str().to_owned(),
            summary.repository_name(),
            summary.path().to_path_buf(),
        );
        let entry = match self.host.alias() {
            Some(alias) => entry.on_host(alias.as_str()),
            None => entry,
        };
        self.session.remember_repository(entry);
    }

    fn catalog_key(&self) -> Option<String> {
        self.summary()
            .map(|summary| format!("{}|{}", summary.id(), summary.path().display()))
    }

    fn cancel_catalog(&mut self) {
        self.catalog_task = None;
        self.catalog_context = None;
    }

    /// A failed read is not retried automatically: it has its own explanation,
    /// and repeating it on every scope change would be a read loop.
    fn ensure_catalog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, LocalRepositoryState::Open { .. })
            && self.catalog.is_none()
            && self.catalog_task.is_none()
            && self.catalog_problem.is_none()
        {
            self.load_catalog(cx);
        }
    }

    pub(crate) fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, LocalRepositoryState::Open { .. }) {
            self.load_catalog(cx);
        }
    }

    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            return;
        };
        let Some(context) = self.catalog_key() else {
            return;
        };
        if self.catalog_task.is_some() {
            return;
        }
        self.catalog_context = Some(context.clone());
        let host = self.host.clone();
        self.catalog_task = Some(cx.spawn(async move |this, cx| {
            let catalog = cx
                .background_spawn(async move { host.read_navigation(&path) })
                .await;
            this.update(cx, |this, cx| this.finish_catalog(context, catalog, cx))
                .ok();
        }));
    }

    fn finish_catalog(
        &mut self,
        context: String,
        catalog: Result<NavigationCatalog, proofread_git::Problem>,
        cx: &mut Context<Self>,
    ) {
        if self.catalog_context.as_deref() != Some(context.as_str())
            || self.catalog_key().as_deref() != Some(context.as_str())
        {
            return;
        }
        self.catalog_task = None;
        match catalog {
            Ok(catalog) => {
                self.catalog_problem = catalog.problem().map(str::to_owned);
                self.catalog = Some(catalog);
                self.count_uncommitted(cx);
            }
            Err(problem) => {
                self.catalog = None;
                self.catalog_problem = Some(problem.message().to_owned());
            }
        }
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
    }

    pub(crate) fn load_more(&mut self, cx: &mut Context<Self>) {
        let through = self.history_entries().len() + HISTORY_PAGE_SIZE;
        self.read_through(through, cx);
    }

    /// For a commit that is somewhere below the rows read: each call asks for
    /// as many rows as there are, so a far commit takes few reads.
    pub(crate) fn read_further(&mut self, cx: &mut Context<Self>) {
        self.read_through(rows_further(self.history_entries().len()), cx);
    }

    pub(crate) fn read_through(&mut self, rows: usize, cx: &mut Context<Self>) {
        if self.page_in_flight {
            return;
        }
        let hidden = self.hidden_refs().clone();
        let epoch = self.eye_epoch;
        let (path, after, target, limit) = match &self.state {
            LocalRepositoryState::Open {
                summary,
                history,
                has_more,
                ..
            } => {
                if !*has_more {
                    return;
                }
                (
                    summary.path().to_path_buf(),
                    history.last().map(|entry| entry.oid().to_owned()),
                    self.target.clone(),
                    rows.saturating_sub(history.len()).max(HISTORY_PAGE_SIZE),
                )
            }
            _ => return,
        };
        let generation = self.session.generation();
        self.page_in_flight = true;
        let host = self.host.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    read_page(
                        &host,
                        &path,
                        target.as_deref(),
                        &hidden,
                        after.as_deref(),
                        limit,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_history(generation, epoch, page, cx)
            })
            .ok();
        }));
    }

    fn finish_history(
        &mut self,
        generation: u64,
        epoch: u64,
        page: Result<proofread_git::HistoryPage, proofread_git::Problem>,
        cx: &mut Context<Self>,
    ) {
        // A stale answer must not release the guard of the page that replaced
        // it; only the request that is still current may do that.
        if !self.session.is_current(generation) || epoch != self.eye_epoch {
            return;
        }
        if let Ok(page) = &page {
            self.forget_missing_hidden_refs(page.ref_tips());
        }
        self.page_in_flight = false;
        let standing = self.standing();
        let LocalRepositoryState::Open {
            summary,
            history,
            graph,
            lanes,
            ref_tips,
            has_more,
            total,
            problem,
        } = &mut self.state
        else {
            return;
        };
        match page {
            Ok(page) => {
                if history.is_empty() {
                    *lanes = first_lanes(
                        summary,
                        page.ref_tips(),
                        self.target.as_deref(),
                        self.eyes.get(summary.id().as_str()).unwrap_or(&NONE_HIDDEN),
                    );
                }
                uncommitted::append(history, graph, lanes, page.entries(), &standing);
                *ref_tips = page.ref_tips().to_vec();
                *has_more = page.has_more();
                *total = page.total();
                *problem = None;
            }
            Err(failure) => {
                *has_more = false;
                *problem = Some(failure.message().to_owned());
            }
        }
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
    }

    fn finish_inspect(
        &mut self,
        generation: u64,
        requested: Option<String>,
        previous: PreviousContext,
        page: Result<proofread_git::HistoryPage, proofread_git::Problem>,
        cx: &mut Context<Self>,
    ) {
        // A stale answer belongs to a cancelled request; it must not release
        // the guard held by the request that replaced it.
        if !self.session.is_current(generation) || self.target != requested {
            return;
        }
        self.page_in_flight = false;
        let standing = self.standing();
        match page {
            Ok(page) => {
                let LocalRepositoryState::Open {
                    history,
                    graph,
                    lanes,
                    ref_tips,
                    has_more,
                    total,
                    problem,
                    ..
                } = &mut self.state
                else {
                    return;
                };
                history.clear();
                graph.clear();
                *lanes = proofread_ui_repositories::graph::GraphLanes::new();
                ref_tips.clear();
                uncommitted::append(history, graph, lanes, page.entries(), &standing);
                *ref_tips = page.ref_tips().to_vec();
                *has_more = page.has_more();
                *total = page.total();
                *problem = None;
                self.notice = None;
            }
            Err(failure) => {
                let shown = requested.as_deref().unwrap_or("HEAD");
                self.restore(previous);
                self.notice = Some(format!(
                    "`{shown}` could not be inspected: {}. The previous history is still shown.",
                    failure.message()
                ));
            }
        }
        self.ensure_catalog(cx);
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
    }

    pub(crate) fn request_commit(
        &mut self,
        commit: &ComparisonId,
        base: ComparisonBase,
        visit: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            self.preparing = None;
            return Err("No repository is open, so the commit cannot be read.".to_owned());
        };
        let Some(oid) = self
            .history_entries()
            .iter()
            .find(|entry| &entry.comparison_id() == commit)
            .map(|entry| entry.oid().to_owned())
        else {
            self.preparing = None;
            return Err(
                "That commit is not part of the history read from this repository.".to_owned(),
            );
        };
        self.uncommitted.cancel();
        let generation = self.session.generation();
        let read = self.next_read(generation, visit);
        let requested = PreparingCommit {
            commit: commit.clone(),
            base: base.clone(),
        };
        let tools = Arc::clone(&self.tools);
        self.preparing = Some((read, requested.clone()));
        #[cfg(test)]
        if self.hold_read(
            read,
            HeldRead::Commit {
                read,
                request: requested.clone(),
            },
        ) {
            return Ok(());
        }
        let host = self.host.clone();
        self.commit_task = Some(cx.spawn(async move |this, cx| {
            let read_review = cx
                .background_spawn(async move {
                    let description = host
                        .describe_commit(&path, &oid)
                        .map_err(|problem| (None, problem.message().to_owned()))?;
                    let review = host
                        .read_commit_based(&path, &oid, &base)
                        .map_err(|problem| {
                            (
                                Some(Box::new(description.clone())),
                                problem.message().to_owned(),
                            )
                        })?;
                    Ok::<_, PreparationFailure>((description, review))
                })
                .await;
            let prepared = match read_review {
                Ok((description, review)) => present(review, CommitReview::comparison, tools, cx)
                    .await
                    .map_err(|message| (Some(Box::new(description)), message)),
                Err(failure) => Err(failure),
            };
            this.update(cx, |this, cx| {
                this.finish_commit(read, requested, prepared, cx)
            })
            .ok();
        }));
        Ok(())
    }

    fn finish_commit(
        &mut self,
        read: ReadId,
        requested: PreparingCommit,
        prepared: Result<PreparedComparison, PreparationFailure>,
        cx: &mut Context<Self>,
    ) {
        if !self.session.is_current(read.0)
            || self.preparing.as_ref() != Some(&(read, requested.clone()))
        {
            return;
        }
        self.preparing = None;
        match prepared {
            Ok((review, presentation)) => {
                cx.emit(LocalGitEvent::Prepared {
                    commit: requested.commit,
                    base: requested.base,
                    review: Box::new(review),
                    presentation: Box::new(presentation),
                });
            }
            Err((description, message)) => cx.emit(LocalGitEvent::PreparationFailed {
                commit: requested.commit,
                base: requested.base,
                description,
                message,
            }),
        }
        cx.notify();
    }

    pub(crate) fn history_entries(&self) -> &[HistoryEntry] {
        match &self.state {
            LocalRepositoryState::Open { history, .. } => history,
            _ => &[],
        }
    }

    pub(crate) fn ref_tips(&self) -> &[RefTip] {
        match &self.state {
            LocalRepositoryState::Open { ref_tips, .. } => ref_tips,
            _ => &[],
        }
    }

    pub(crate) fn has_more(&self) -> bool {
        match &self.state {
            LocalRepositoryState::Open { has_more, .. } => *has_more,
            _ => false,
        }
    }

    pub(crate) fn history_rows(&self) -> usize {
        let standing = self.graph_rows().len() - self.history_entries().len();
        let commits = match &self.state {
            // A failed read ends the history at what was read.
            LocalRepositoryState::Open {
                history,
                total,
                has_more: true,
                ..
            } => (*total).max(history.len()),
            LocalRepositoryState::Open { history, .. } => history.len(),
            _ => 0,
        };
        commits + standing
    }

    pub(crate) fn ready_for_next_page(&self) -> bool {
        self.has_more() && !self.page_in_flight
    }
}

impl EventEmitter<LocalGitEvent> for LocalGit {}

impl LocalGit {
    fn forget_missing_hidden_refs(&mut self, tips: &[RefTip]) {
        let Some(repository) = self
            .summary()
            .map(|summary| summary.id().as_str().to_owned())
        else {
            return;
        };
        let Some(hidden) = self.eyes.get_mut(&repository) else {
            return;
        };
        let names = tips.iter().map(|tip| tip.name());
        if hidden.retain_existing(names) {
            self.eyes_pruned = true;
            if hidden.is_empty() {
                self.eyes.remove(&repository);
            }
        }
    }
}

/// The diff of a review already read. The read and this are two tasks, so a
/// request that is replaced during its read never costs a diff.
async fn present<R: Send + 'static>(
    review: R,
    comparison: fn(&R) -> &Comparison,
    tools: Arc<ComparisonTools>,
    cx: &AsyncApp,
) -> Result<(R, ComparisonPresentation), String> {
    cx.background_spawn(async move {
        let presentation = ComparisonPresentation::prepare(comparison(&review), &tools)?;
        Ok((review, presentation))
    })
    .await
}

fn read_page(
    host: &RepositoryHost,
    path: &Path,
    target: Option<&str>,
    hidden: &HiddenRefs,
    after: Option<&str>,
    limit: usize,
) -> Result<proofread_git::HistoryPage, proofread_git::Problem> {
    let scope = match target {
        Some(name) => HistoryScope::Ref(name),
        None => HistoryScope::Visible { hidden },
    };
    host.read_history_scoped(path, scope, after, limit)
}

fn push_entry(lanes: &mut GraphLanes, entry: &HistoryEntry) -> GraphRow {
    lanes.push_refs(entry.oid(), entry.parents(), &branches_of(entry))
}

fn branches_of(entry: &HistoryEntry) -> Vec<&str> {
    entry
        .refs()
        .iter()
        .filter(|reference| {
            matches!(
                reference.kind(),
                RefKind::LocalBranch | RefKind::RemoteTracking
            )
        })
        .map(|reference| reference.name())
        .collect()
}

/// A hidden checked-out branch holds no lane: its commit may not be listed.
fn first_lanes(
    summary: &RepositorySummary,
    tips: &[RefTip],
    target: Option<&str>,
    hidden: &HiddenRefs,
) -> GraphLanes {
    if target.is_some() {
        return GraphLanes::new();
    }
    let Some(checked_out) = checked_out_ref(summary.head()) else {
        return GraphLanes::new();
    };
    if hidden.contains(&checked_out) {
        return GraphLanes::new();
    }
    tips.iter()
        .find(|tip| tip.name() == checked_out)
        .map_or_else(GraphLanes::new, |tip| {
            GraphLanes::with_trunk_ref(tip.oid(), tip.name())
        })
}

pub(crate) fn checked_out_ref(head: &HeadState) -> Option<String> {
    match head {
        HeadState::Branch { name } => Some(format!("refs/heads/{name}")),
        HeadState::Detached { .. } => Some("HEAD".to_owned()),
        _ => None,
    }
}

pub(crate) fn head_label(head: &HeadState) -> String {
    match head {
        HeadState::Branch { name } => format!("branch {name}"),
        HeadState::Detached { short_oid } => format!("detached at {short_oid}"),
        HeadState::Unborn { branch: Some(name) } => format!("unborn {name}"),
        HeadState::Unborn { branch: None } => "unborn".to_owned(),
        _ => "head unknown".to_owned(),
    }
}

/// A page is one message from a remote host, which has a size limit: past this
/// many rows the next step no longer doubles.
const MOST_ROWS_A_STEP: usize = 4_000;

fn rows_further(read: usize) -> usize {
    read + read.min(MOST_ROWS_A_STEP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_repository_session::adopt_fresh;
    use proofread_review::ComparisonTools;

    #[gpui_kit::test]
    fn an_abandoned_handoff_cannot_finish_a_later_checkout(cx: &mut gpui_kit::TestAppContext) {
        let (_dir, before, _) = real_summaries();
        let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
        let events = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = events.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&local, move |_, event, _| {
                if matches!(event, LocalGitEvent::CheckoutSettled) {
                    seen.set(seen.get() + 1);
                }
            })
        });
        let (old_operation, old_generation) = cx.update(|cx| {
            local.update(cx, |local, cx| {
                let operation = local.session.begin_settlement("old".to_owned());
                let generation = local.session.generation();
                assert!(local.session.await_handoff(generation), "an owned command");
                local.begin_navigation(cx);
                local.begin_request();
                assert!(
                    local.session.pending_operation().is_none(),
                    "new navigation cancels only the read-only handoff"
                );
                (operation, generation)
            })
        });
        assert_eq!(
            events.get(),
            1,
            "canceling the handoff must re-ask a deferred close even without a save"
        );
        let current = cx.update(|cx| {
            local.update(cx, |local, cx| {
                let current = local.session.begin_settlement("current".to_owned());
                assert_eq!(
                    local.session.pending_operation(),
                    Some(current),
                    "the new command"
                );
                local.finish_open(old_generation, 0, RepositoryOpen::Ready(before), None, cx);
                local.settle_owned_checkout(old_operation, cx);
                assert_eq!(
                    local.session.pending_operation(),
                    Some(current),
                    "an old callback cannot release a newer owner"
                );
                local.begin_navigation(cx);
                assert_eq!(
                    local.session.pending_operation(),
                    Some(current),
                    "navigation cannot abandon a write or its required read-back"
                );
                current
            })
        });
        assert_eq!(
            events.get(),
            1,
            "stale callbacks are not terminal events for the current command"
        );
        cx.update(|cx| local.update(cx, |local, cx| local.settle_owned_checkout(current, cx)));
        assert_eq!(
            events.get(),
            2,
            "only the current owner completes its command"
        );
    }

    #[gpui_kit::test]
    fn a_ref_scope_change_during_a_catalog_read_keeps_the_read_alive(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let dir = tempfile::TempDir::new().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let empty = repository
            .treebuilder(None)
            .expect("a tree builder")
            .write()
            .expect("an empty tree");
        let tree = repository.find_tree(empty).expect("a tree");
        let commit = repository
            .commit(Some("HEAD"), &signature, &signature, "Root", &tree, &[])
            .expect("a commit");
        repository
            .branch("review", &repository.find_commit(commit).unwrap(), false)
            .expect("a review branch");
        let review = dir.path().join("review-checkout");
        let reference = repository
            .find_reference("refs/heads/review")
            .expect("the review ref");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        repository
            .worktree("review", &review, Some(&options))
            .expect("a linked worktree");
        let path = dir.path().to_path_buf();

        let local =
            cx.update(|cx| cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx)));
        cx.update(|cx| local.update(cx, |local, cx| local.open(path.clone(), cx)));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && cx.update(|cx| local.read(cx).history_entries().is_empty())
        {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !cx.update(|cx| local.read(cx).history_entries().is_empty()),
            "the repository opened"
        );

        cx.update(|cx| {
            local.update(cx, |local, cx| {
                local.catalog = None;
                local.catalog_problem = None;
                local.catalog_context = None;
                local.catalog_task = None;
                local.load_catalog(cx);
                assert!(
                    local.catalog_task.is_some(),
                    "the catalog read is in flight"
                );
                local
                    .inspect_ref(Some("refs/heads/main".to_owned()), cx)
                    .expect("a ref can be inspected");
                assert!(
                    local.catalog_task.is_some(),
                    "changing the ref scope does not cancel the catalog read"
                );
            });
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && cx.update(|cx| local.read(cx).catalog().is_none())
        {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cx.update(|cx| {
            let local = local.read(cx);
            let catalog = local
                .catalog()
                .expect("the catalog read still delivered its answer");
            assert!(
                catalog
                    .worktrees()
                    .iter()
                    .any(|entry| entry.path() == review.as_path()),
                "the linked checkout is listed despite the scope change"
            );
            assert_eq!(
                local.target(),
                Some("refs/heads/main"),
                "the requested ref scope is still the one inspected"
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn the_checkout_key_names_the_actual_checkout_not_the_typed_path() {
        let (checkout, before, _after) = real_summaries();
        let aliases = tempfile::TempDir::new().expect("a temporary alias directory");
        let alias_path = aliases.path().join("checkout-alias");
        std::os::unix::fs::symlink(checkout.path(), &alias_path).expect("a checkout alias");
        let alias = proofread_git::open(&alias_path)
            .summary()
            .expect("the repository opened through its alias")
            .clone();
        assert_ne!(before.path(), alias.path(), "the typed paths differ");
        assert_eq!(
            checkout_key(&before),
            checkout_key(&alias),
            "one physical checkout has one key through a symlink"
        );
        assert_eq!(
            checkout_key(&alias),
            CheckoutKey::new(alias.id().clone(), alias.workdir(), alias.path()),
            "the key is built from the workdir Git reports"
        );

        let repository = git2::Repository::open(checkout.path()).expect("the repository");
        let linked_dir = tempfile::TempDir::new().expect("a temporary checkout");
        let linked = linked_dir.path().join("linked");
        let head = repository
            .head()
            .and_then(|head| head.peel_to_commit())
            .expect("the head commit");
        repository
            .branch("linked", &head, false)
            .expect("a linked branch");
        let reference = repository
            .find_reference("refs/heads/linked")
            .expect("the branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(&reference));
        repository
            .worktree("linked", &linked, Some(&options))
            .expect("a linked worktree");
        let linked_summary = proofread_git::open(&linked)
            .summary()
            .expect("the linked checkout")
            .clone();
        assert_eq!(before.id(), linked_summary.id(), "one repository identity");
        assert_ne!(
            checkout_key(&before),
            checkout_key(&linked_summary),
            "a linked worktree is another checkout"
        );
    }

    fn real_summaries() -> (tempfile::TempDir, RepositorySummary, RepositorySummary) {
        let dir = tempfile::TempDir::new().expect("a temporary repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = git2::Repository::init_opts(dir.path(), &options).expect("a repository");
        let signature = git2::Signature::new(
            "Ada Lovelace",
            "ada@example.com",
            &git2::Time::new(1_709_543_520, 60),
        )
        .expect("a signature");
        let empty = repository
            .treebuilder(None)
            .expect("a tree builder")
            .write()
            .expect("an empty tree");
        let tree = repository.find_tree(empty).expect("a tree");
        let first = repository
            .commit(Some("HEAD"), &signature, &signature, "Root", &tree, &[])
            .expect("a commit");
        let second = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "Next",
                &tree,
                &[&repository.find_commit(first).expect("the commit")],
            )
            .expect("a commit");
        repository
            .branch("review", &repository.find_commit(first).unwrap(), false)
            .expect("a review branch");
        let before = proofread_git::open(dir.path())
            .summary()
            .expect("the opened repository")
            .clone();
        let request = CheckoutRequest::new(
            before.path().to_path_buf(),
            before.id().clone(),
            before.head().clone(),
            before.head_oid().map(str::to_owned),
            "refs/heads/review",
            first.to_string(),
        );
        let outcome = proofread_git::checkout_branch(request);
        assert!(
            matches!(outcome, CheckoutOutcome::CheckedOut { .. }),
            "the fixture checks out: {outcome:?}"
        );
        let after = proofread_git::open(dir.path())
            .summary()
            .expect("the reopened repository")
            .clone();
        assert_ne!(
            before.head_oid(),
            after.head_oid(),
            "the branches differ: {second}"
        );
        (dir, before, after)
    }

    #[gpui_kit::test]
    fn a_write_records_its_branch_even_while_nothing_is_displayed(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (dir, before, after) = real_summaries();
        // `real_summaries` leaves the fixture on `review`; put it back on `main`
        // so the write in this test has a real switch to perform.
        {
            let repository = git2::Repository::open(dir.path()).expect("the fixture");
            repository
                .set_head("refs/heads/main")
                .expect("main as the checked-out branch");
            let mut checkout = git2::build::CheckoutBuilder::new();
            checkout.force();
            repository
                .checkout_head(Some(&mut checkout))
                .expect("the main tree");
        }
        let review = after.head().clone();
        let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
        let path = before.path().to_path_buf();
        cx.update(|cx| local.update(cx, |local, cx| local.open(path.clone(), cx)));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && cx.update(|cx| local.read(cx).catalog().is_none())
        {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let tip = cx
            .update(|cx| {
                local.read(cx).catalog().and_then(|catalog| {
                    catalog
                        .refs()
                        .iter()
                        .find(|tip| tip.name() == "refs/heads/review")
                        .cloned()
                })
            })
            .expect("the review branch is in the catalog");
        cx.update(|cx| {
            local
                .update(cx, |local, cx| local.checkout(&tip, cx))
                .expect("the write starts")
        });
        cx.update(|cx| local.update(cx, |local, cx| local.open(path.clone(), cx)));
        let opening =
            cx.update(|cx| matches!(local.read(cx).state(), LocalRepositoryState::Opening { .. }));
        assert!(
            opening,
            "the workspace shows no summary when the write finishes"
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && cx.update(|cx| {
                local
                    .read(cx)
                    .summary()
                    .map(|summary| summary.head().clone())
            }) != Some(review.clone())
        {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cx.update(|cx| {
            let local = local.read(cx);
            assert_eq!(
                local.summary().map(|summary| summary.head().clone()),
                Some(review),
                "the reopened checkout shows the branch the write landed on"
            );
            let fresh = match local
                .session
                .fresh()
                .expect("the write recorded its actual branch")
            {
                FreshReadback::Summary { summary, .. } => summary.clone(),
                _ => panic!("the write recorded a summary, not an unavailable state"),
            };
            assert_eq!(
                checkout_key(&fresh),
                checkout_key(local.summary().expect("a summary")),
                "the record names the checkout that is shown"
            );
            assert!(
                local
                    .history_entries()
                    .iter()
                    .any(|entry| entry.oid() == fresh.head_oid().unwrap_or_default()),
                "the rows were read after the write, not before it"
            );
            assert!(
                local
                    .ref_tips()
                    .iter()
                    .all(|tip| tip.kind() != crate::local_git::tests::head_kind()
                        || tip.oid() == fresh.head_oid().unwrap_or_default()),
                "no tip still names the branch the checkout left"
            );
        });
        drop(dir);
    }

    fn head_kind() -> proofread_git::RefKind {
        proofread_git::RefKind::Head
    }

    #[gpui_kit::test]
    fn a_read_back_failure_is_recorded_and_older_health_cannot_replace_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (dir, before, _after) = real_summaries();
        let path = before.path().to_path_buf();
        let key = checkout_key(&before);
        let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
        cx.update(|cx| local.update(cx, |local, cx| local.open(path.clone(), cx)));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && cx.update(|cx| local.read(cx).summary().is_none())
        {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            cx.update(|cx| local.read(cx).summary().is_some()),
            "the healthy state is on screen before the damage"
        );
        let started = cx.update(|cx| local.read(cx).session.summary_version());
        let gitdir = dir.path().join(".git");
        let retained = dir.path().join("git-retained");
        std::fs::rename(&gitdir, &retained).expect("move the Git directory aside");
        let unusable = proofread_git::open(&path);
        let problem = match &unusable {
            RepositoryOpen::Unusable { problem, .. } => problem.clone(),
            other => panic!("the damaged fixture must be unusable: {other:?}"),
        };

        cx.update(|cx| local.update(cx, |local, cx| local.open(path.clone(), cx)));
        let generation = cx.update(|cx| local.read(cx).session.generation());
        assert!(
            cx.update(|cx| {
                matches!(local.read(cx).state(), LocalRepositoryState::Opening { .. })
            }),
            "nothing is displayed when the read-back fails"
        );

        cx.update(|cx| {
            local.update(cx, |local, cx| {
                let epoch = local.eye_epoch;
                local.finish_refresh(
                    generation,
                    epoch,
                    false,
                    before.id().clone(),
                    key.clone(),
                    path.clone(),
                    unusable,
                    None,
                    cx,
                )
            })
        });
        cx.update(|cx| {
            let local = local.read(cx);
            let record = local.session.fresh().expect("the failure is recorded");
            assert!(
                matches!(record, FreshReadback::Unavailable { .. }),
                "the record is the unreadable truth, not a summary"
            );
            assert_eq!(
                record.checkout(),
                &key,
                "it is keyed to the written checkout"
            );
            assert!(
                local.summary().is_none(),
                "no summary is invented for a checkout that could not be read"
            );
        });

        cx.update(|cx| {
            local.update(cx, |local, cx| {
                local.finish_open(
                    generation,
                    started,
                    RepositoryOpen::Ready(before.clone()),
                    None,
                    cx,
                )
            })
        });
        cx.update(|cx| {
            let local = local.read(cx);
            assert!(
                matches!(local.state(), LocalRepositoryState::Failed { .. }),
                "the older healthy read shows the checkout as unreadable, not as healthy"
            );
            assert!(
                local.summary().is_none(),
                "no healthy branch is presented after the failure"
            );
        });

        let other_dir = tempfile::TempDir::new().expect("a second repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        git2::Repository::init_opts(other_dir.path(), &options).expect("a second repository");
        let other = proofread_git::open(other_dir.path())
            .summary()
            .expect("the second repository opens")
            .clone();
        cx.update(|cx| {
            let local = local.read(cx);
            let (adopt, clear) = adopt_fresh(started, local.session.fresh(), &checkout_key(&other));
            assert!(
                adopt.is_none() && !clear,
                "another repository's read neither adopts nor spends this record"
            );
        });

        std::fs::rename(&retained, &gitdir).expect("restore the Git directory");
        let repaired = proofread_git::open(&path)
            .summary()
            .expect("the repaired repository opens")
            .clone();
        let newer = cx.update(|cx| local.read(cx).session.summary_version());
        cx.update(|cx| {
            local.update(cx, |local, cx| {
                local.finish_open(
                    generation,
                    newer,
                    RepositoryOpen::Ready(repaired.clone()),
                    None,
                    cx,
                )
            })
        });
        cx.update(|cx| {
            let local = local.read(cx);
            assert_eq!(
                local.summary().map(|summary| summary.head().clone()),
                Some(repaired.head().clone()),
                "a read at least as new as the record shows the repaired checkout"
            );
        });
        assert!(!problem.is_empty(), "the failure had a reason: {problem}");
    }

    #[gpui_kit::test]
    fn a_commit_far_below_the_rows_read_is_reached_in_few_reads(cx: &mut gpui_kit::TestAppContext) {
        let (dir, _, _) = real_summaries();
        {
            let repository = git2::Repository::open(dir.path()).expect("the fixture");
            let signature =
                git2::Signature::now("Ada Lovelace", "ada@example.com").expect("a signature");
            for number in 0..900 {
                let parent = repository
                    .head()
                    .and_then(|head| head.peel_to_commit())
                    .expect("the head commit");
                repository
                    .commit(
                        Some("HEAD"),
                        &signature,
                        &signature,
                        &format!("Commit {number}"),
                        &parent.tree().expect("a tree"),
                        &[&parent],
                    )
                    .expect("a commit");
            }
        }
        let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
        cx.update(|cx| local.update(cx, |local, cx| local.open(dir.path().to_path_buf(), cx)));
        let rows = |cx: &mut gpui_kit::TestAppContext| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                cx.run_until_parked();
                let (rows, settled) = cx.update(|cx| {
                    let local = local.read(cx);
                    (local.history_entries().len(), !local.page_in_flight)
                });
                if rows > 0 && settled {
                    return rows;
                }
                assert!(std::time::Instant::now() < deadline, "a page was read");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let mut read = vec![rows(cx)];
        while cx.update(|cx| local.read(cx).has_more()) {
            cx.update(|cx| local.update(cx, |local, cx| local.read_further(cx)));
            read.push(rows(cx));
        }
        assert_eq!(read, [50, 100, 200, 400, 800, 902]);
        assert_eq!(rows_further(3_200), 6_400);
        assert_eq!(rows_further(12_800), 16_800);
        let oids: Vec<String> = cx.update(|cx| {
            let entries = local.read(cx).history_entries();
            entries.iter().map(|entry| entry.oid().to_owned()).collect()
        });
        let whole = proofread_git::read_history(dir.path(), None, 1000).expect("the history");
        let whole: Vec<&str> = whole.entries().iter().map(|entry| entry.oid()).collect();
        assert_eq!(oids, whole);
    }

    #[gpui_kit::test]
    fn a_commit_that_cannot_be_requested_says_why_instead_of_waiting(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|cx| {
            let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
            let unknown = ComparisonId::new("git/0000000000000000000000000000000000000000");
            let outcome = local.update(cx, |local, cx| {
                local.request_commit(&unknown, ComparisonBase::FirstParent, 0, cx)
            });
            let problem = outcome.expect_err("no repository is open, so nothing can be read");
            assert!(
                problem.contains("No repository is open"),
                "the reason names the missing repository: {problem}"
            );
            assert!(
                matches!(local.read(cx).state(), LocalRepositoryState::Closed),
                "a request that cannot start leaves no pending state"
            );
        });
    }
}
