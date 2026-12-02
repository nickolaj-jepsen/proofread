//! The local-repository capability: what is open, what its history is, and the
//! one commit comparison being prepared for it.
//!
//! This owner is deliberately narrow. It holds the repository the user opened,
//! the bounded history pages read so far, and at most one in-flight commit
//! preparation with the generation it belongs to. The window composes this
//! entity; it does not keep repository state itself, and no Git handle or
//! libgit2 type is stored here — every read opens and drops its own repository
//! on the background executor and returns owned review data.
//!
//! Results are applied only when the request that produced them is still
//! current: opening another repository increments the generation and cancels the
//! previous open, history, and commit work, so a late answer for a repository or
//! commit the workspace no longer shows is dropped instead of displayed.
//!
//! # One write, owned separately from browsing
//!
//! Checking out an existing local branch is the workspace's only repository
//! mutation. It is owned by this capability rather than by a view because a
//! checkout that has started must not be abandoned when the browsing context it
//! was requested from changes: the write tracker and its task are deliberately
//! outside the request generation that cancels reads, and only the operation's
//! own completion clears them. One checkout at a time is enough, and a second
//! request while one is running is refused instead of queued.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{AppContext as _, Context, EventEmitter, Task};
use proofread_git::{
    BranchRequest, CheckoutOutcome, CheckoutRequest, CommitDescription, CommitReview,
    ComparisonBase, HISTORY_PAGE_SIZE, HeadState, HistoryEntry, NavigationCatalog, RefKind, RefTip,
    RepositoryId, RepositoryOpen, RepositorySummary,
};
use proofread_review::{BranchComparison, ComparisonId, ComparisonTools, PinnedRevision};

use crate::graph::{GraphLanes, GraphRow};
use crate::presentation::ComparisonPresentation;

/// What the workspace knows about the repository it is showing.
#[derive(Clone)]
pub(crate) enum LocalRepositoryState {
    /// No repository has been opened in this session.
    Closed,
    /// A path is being opened on the background executor.
    Opening {
        /// The path the user asked to open.
        path: PathBuf,
    },
    /// A repository with commits is open, with the pages read so far.
    Open {
        /// The opened repository and the checkout it came from.
        ///
        /// Boxed because the open state carries several collections beside it;
        /// the enum is not copied per frame, and the smaller variant keeps a
        /// closed or loading workspace cheap to hold.
        summary: Box<RepositorySummary>,
        /// The bounded history read so far, newest first.
        history: Vec<HistoryEntry>,
        /// The graph rows read so far, one per history entry, in the same order.
        graph: Vec<GraphRow>,
        /// The lanes the graph is currently drawing, carried to the next page
        /// so a page boundary is invisible in the topology.
        lanes: GraphLanes,
        /// Every reference the repository holds and the commit it names.
        ref_tips: Vec<RefTip>,
        /// Whether more commits remain on disk.
        has_more: bool,
        /// Why the next page could not be read, when it could not.
        problem: Option<String>,
    },
    /// The chosen path is not a repository Proofread can read.
    Failed {
        /// The path the user asked to open.
        path: PathBuf,
        /// Why it could not be opened.
        problem: String,
    },
}

/// A repository visited recently, so the picker can return to it.
///
/// The list is navigation memory, not review state: it holds the canonical
/// shared repository, its name, and the checkout to reopen. It begins empty in
/// a fresh session; the composition may seed it from the workspace state a
/// previous run committed, and every entry is opened through the ordinary
/// `open` path, so nothing about a checkout is trusted from the record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KnownRepository {
    repository: String,
    path: PathBuf,
    name: String,
}

impl KnownRepository {
    /// A repository the picker offers, by its canonical shared identity.
    pub(crate) fn new(
        repository: impl Into<String>,
        name: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repository: repository.into(),
            name: name.into(),
            path: path.into(),
        }
    }

    /// The canonical shared-repository identity, which outlives a checkout.
    pub(crate) fn repository(&self) -> &str {
        &self.repository
    }

    /// The checkout directory to open to return to this repository.
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The name the picker shows for it: the shared repository's name.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

/// The context one navigation request was started from, kept so a failed
/// switch restores everything the workspace was showing instead of destroying a
/// usable context.
#[derive(Clone)]
struct PreviousContext {
    state: LocalRepositoryState,
    /// The write version when this context was captured.
    summary_version: u64,
    target: Option<String>,
    catalog: Option<NavigationCatalog>,
    catalog_problem: Option<String>,
}

/// The checkout that is running, for the workspace to name while it waits.
#[derive(Clone)]
struct RunningCheckout {
    /// The shared repository the checkout belongs to.
    repository: RepositoryId,
    /// The checkout's actual identity, captured from native data when the write
    /// was requested, so its read-back truth is keyed without guessing.
    checkout: CheckoutKey,
    /// The checkout the write belongs to.
    ///
    /// The browsing context can be replaced while the write runs, so the write
    /// remembers the checkout it started in instead of reading whatever is open
    /// when it finishes.
    path: PathBuf,
    /// The branch name as the user reads it.
    branch: String,
    /// The user's navigation intent when the write was requested.
    ///
    /// An outcome may describe or re-read the context it came from, but it may
    /// never replace a context the user chose after asking for it.
    intent: u64,
}

/// The identity of one existing checkout, as a write's metadata names it.
///
/// It is the shared repository *and* the checkout's actual working directory as
/// Git reports it — never the string the user typed. The same physical checkout
/// can be opened as `.`, as a relative path, or as an absolute one, and a write's
/// truth has to reach it under every accepted spelling. A bare repository has no
/// working directory, so the path it was opened from is the best identity there.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckoutKey {
    repository: RepositoryId,
    worktree: PathBuf,
}

impl CheckoutKey {
    /// The identity of the checkout a summary describes.
    fn of(summary: &RepositorySummary) -> Self {
        Self {
            repository: summary.id().clone(),
            worktree: summary.workdir().unwrap_or(summary.path()).to_path_buf(),
        }
    }
}

/// The newest post-write truth about one checkout's `HEAD`.
///
/// A checkout changes the branch a worktree stands on, and a read can be in
/// flight across that change: it captured the checkout before the write and
/// arrived after it. The fresh summary is kept with the version it belongs to,
/// so a later landing read adopts it instead of restoring the old branch.
#[derive(Clone)]
enum FreshReadback {
    /// The checkout was read back and stands on this branch.
    Summary {
        version: u64,
        checkout: CheckoutKey,
        summary: RepositorySummary,
    },
    /// The checkout could not be read back. The state it showed before is no
    /// longer known to be true, so it may not be presented as healthy.
    Unavailable {
        version: u64,
        checkout: CheckoutKey,
        path: PathBuf,
        problem: String,
    },
}

impl FreshReadback {
    fn version(&self) -> u64 {
        match self {
            Self::Summary { version, .. } | Self::Unavailable { version, .. } => *version,
        }
    }

    fn checkout(&self) -> &CheckoutKey {
        match self {
            Self::Summary { checkout, .. } | Self::Unavailable { checkout, .. } => checkout,
        }
    }
}

/// Whether a finished write may supersede the reads that are already in flight.
///
/// Only when the reviewer has asked for nothing newer: a pending worktree,
/// repository, or scope request is theirs, and a write that superseded the read
/// generation would drop it for ever.
fn write_may_supersede(write_intent: u64, current_intent: u64) -> bool {
    write_intent == current_intent
}

/// What a read must show, given the newest read-back a write recorded.
///
/// `started` is the write version the read began at. A record newer than that is
/// the truth for the same checkout, so the read adopts it — a summary, or the
/// fact that the checkout cannot be read at all, which must not be replaced by an
/// older healthy looking state. A read that started at or after the record is at
/// least as new, so the record is spent and the read speaks for itself. A record
/// for another checkout is never adopted.
fn adopt_fresh(
    started: u64,
    fresh: Option<&FreshReadback>,
    read: &RepositorySummary,
) -> (Option<FreshReadback>, bool) {
    let Some(fresh) = fresh else {
        return (None, false);
    };
    if fresh.checkout() != &CheckoutKey::of(read) {
        return (None, false);
    }
    if fresh.version() > started {
        (Some(fresh.clone()), false)
    } else {
        (None, true)
    }
}

/// A status line about one checkout.
///
/// It is tied to the checkout it describes, so a reason from one repository or
/// worktree is never shown beside another.
struct CheckoutNotice {
    repository: RepositoryId,
    path: PathBuf,
    message: String,
}

/// How many visited repositories the in-memory picker keeps.
const MAX_KNOWN_REPOSITORIES: usize = 8;
/// A comparison that was prepared, with its commit's facts and presentation.
type PreparedComparison = (CommitReview, ComparisonPresentation);

/// Why a comparison could not be prepared, with the commit's own facts when the
/// commit itself could be read.
type PreparationFailure = (Option<Box<CommitDescription>>, String);

/// One commit comparison the workspace asked for.
///
/// The commit's own identity says which history row is being reviewed; the base
/// says which of its parents the comparison is against. Both are part of the
/// request, so an answer for an abandoned parent cannot be taken for the
/// current one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparingCommit {
    commit: ComparisonId,
    base: ComparisonBase,
}

impl PreparingCommit {
    /// The commit's own comparison identity, which is its history row.
    pub(crate) fn commit(&self) -> &ComparisonId {
        &self.commit
    }

    /// The baseline the comparison is being prepared against.
    pub(crate) fn base(&self) -> &ComparisonBase {
        &self.base
    }
}

/// What changed in the local-repository capability.
#[derive(Clone)]
pub(crate) enum LocalGitEvent {
    /// The repository, its history, or its loading state changed.
    RepositoryChanged,
    /// A commit's comparison is prepared and ready to display.
    Prepared {
        /// The commit this result belongs to, whatever baseline it used.
        commit: ComparisonId,
        /// The baseline this result was read against.
        base: ComparisonBase,
        /// The commit's metadata, parents, and explicit comparison.
        review: Box<CommitReview>,
        /// The presentation computed off the UI thread.
        presentation: Box<ComparisonPresentation>,
    },
    /// A commit's comparison could not be prepared.
    PreparationFailed {
        /// The commit this failure belongs to.
        commit: ComparisonId,
        /// The baseline that could not be read.
        base: ComparisonBase,
        /// The commit's own facts, when the commit itself could be read: they
        /// let the workspace keep naming the commit and offering the parents it
        /// really has after the chosen baseline failed.
        description: Option<Box<CommitDescription>>,
        /// Why it could not be prepared.
        message: String,
    },
    /// A branch comparison is prepared and ready to display.
    BranchPrepared {
        /// The request this result answers, pinned revisions and mode included.
        request: BranchRequest,
        /// The resolved revisions and the comparison they produced.
        review: Box<BranchComparison>,
        /// The presentation computed off the UI thread.
        presentation: Box<ComparisonPresentation>,
    },
    /// A branch comparison could not be prepared.
    BranchPreparationFailed {
        /// The request that failed.
        request: BranchRequest,
        /// Why it could not be prepared.
        message: String,
    },
    /// A checkout was requested, finished, or gained a status line.
    ///
    /// The workspace redraws; nothing it displays is re-read on this event, so
    /// a request that is merely starting does not disturb the review on screen.
    CheckoutStatusChanged,
    /// The owned checkout command reached its terminal state.
    ///
    /// A write is only the first half of the command: its own read-back, or the
    /// read-only open of the worktree that owns an occupied branch, is what makes
    /// the actual state known. This is emitted whenever that settlement is
    /// released — including when the checkout is not the one on screen or could
    /// not be read back — so a deferred normal close is re-asked once the truth
    /// is recorded, and never before.
    CheckoutSettled,
    /// A branch checkout finished, whichever way it finished.
    ///
    /// Everything the workspace showed before — the selected comparison, the
    /// inspected ref scope, the prepared plugin result — described the checkout
    /// as it was before the attempt, so the owner discards it and re-reads the
    /// actual repository instead of labelling it optimistically.
    CheckoutFinished,
    /// Where the branches a review was pinned from point now.
    TipsChecked {
        /// The pinned target the lookup started from.
        base: PinnedRevision,
        /// The pinned feature the lookup started from.
        head: PinnedRevision,
        /// What became of both, or why it could not be read.
        result: Result<proofread_git::BranchTips, String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CheckoutOperation(u64);

/// A checkout command whose *actual* state is still being established.
///
/// The raw write is tracked separately (`checkout`) and is never abandoned; this
/// records the settlement that follows it — the written checkout's own
/// read-back, or the read-only open of the worktree that already owns the
/// branch. A normal close waits for it, and it is released with an event even
/// when the checkout is not the one on screen or could not be read back. At most
/// one is outstanding: a second command is refused while one is running, so the
/// operation id identifies it even if an abandoned handoff answers later.
struct PendingSettlement {
    operation: CheckoutOperation,
    branch: String,
    /// Only this read-only handoff may be superseded by user navigation.
    handoff_generation: Option<u64>,
}

/// The local-repository capability owner.
pub(crate) struct LocalGit {
    state: LocalRepositoryState,
    /// Incremented whenever the repository context is replaced; results from an
    /// older generation are dropped.
    generation: u64,
    /// The comparison currently being prepared, if any.
    preparing: Option<PreparingCommit>,
    /// The full name of the ref whose history is being inspected, or `None` for
    /// the workspace's default history (every available tip).
    target: Option<String>,
    /// The open repository's existing worktrees and refs, when read.
    catalog: Option<NavigationCatalog>,
    /// Why the catalog could not be read, when it could not.
    catalog_problem: Option<String>,
    /// The repository + checkout the catalog read belongs to.
    ///
    /// The catalog describes a repository and its checkouts, not the ref scope
    /// being inspected, so it is validated against this identity rather than
    /// against the per-request generation.
    catalog_context: Option<String>,
    /// Why the last navigation attempt failed, while the previous context stays
    /// usable. Cleared by the next successful navigation.
    notice: Option<String>,
    /// Repositories visited in this session, most recent first.
    repositories: Vec<KnownRepository>,
    /// The tools every comparison is prepared through, shared with the
    /// background executor.
    tools: Arc<ComparisonTools>,
    /// The checkout request that is running, if one is.
    ///
    /// It is not cleared by a new browsing request: an operation that already
    /// started writing keeps its owner and its task until it finishes.
    checkout: Option<RunningCheckout>,
    checkout_task: Option<Task<()>>,
    /// The owned settlement a checkout command still owes after its write.
    pending_settlement: Option<PendingSettlement>,
    next_checkout_operation: u64,
    /// What the last checkout could not do, or what it is waiting on.
    checkout_notice: Option<CheckoutNotice>,
    /// The read that makes a written checkout's state current again.
    ///
    /// It is deliberately outside the request generation: a newer browse read
    /// may supersede its rows, but the checkout's actual `HEAD` is a fact that
    /// still has to reach the workspace.
    refresh_task: Option<Task<()>>,
    /// How many times a write has published a fresh summary.
    ///
    /// A read that started before the current value can still describe the
    /// branch the checkout stood on before the write.
    mutation: u64,
    /// The newest read-back truth about the checkout a write changed.
    fresh: Option<FreshReadback>,
    /// Incremented whenever the user asks for a different context.
    ///
    /// A checkout outcome is applied to the context it belongs to, which is not
    /// necessarily the context on screen when it arrives.
    intent: u64,
    open_task: Option<Task<()>>,
    /// Whether a history page is already being read.
    ///
    /// Two reads started from the same cursor would append the same rows twice,
    /// so a request that arrives while one is in flight is dropped instead: the
    /// page it would have read is the page already on its way.
    page_in_flight: bool,
    history_task: Option<Task<()>>,
    commit_task: Option<Task<()>>,
    /// The branch comparison being prepared, if any.
    ///
    /// It is a separate request from `preparing`: a branch comparison is not a
    /// commit of the history, so it neither needs the history read nor shares a
    /// slot with the commit the reviewer last selected.
    preparing_branch: Option<BranchRequest>,
    branch_task: Option<Task<()>>,
    /// The lookup of where a branch review's names point now.
    tips_task: Option<Task<()>>,
    catalog_task: Option<Task<()>>,
}

impl LocalGit {
    /// Create the capability in its closed state.
    pub(crate) fn new(tools: Arc<ComparisonTools>, _cx: &mut Context<Self>) -> Self {
        Self {
            state: LocalRepositoryState::Closed,
            generation: 0,
            preparing: None,
            target: None,
            catalog: None,
            catalog_problem: None,
            catalog_context: None,
            notice: None,
            repositories: Vec::new(),
            tools,
            checkout: None,
            checkout_task: None,
            pending_settlement: None,
            next_checkout_operation: 0,
            checkout_notice: None,
            refresh_task: None,
            mutation: 0,
            fresh: None,
            intent: 0,
            open_task: None,
            page_in_flight: false,
            history_task: None,
            commit_task: None,
            preparing_branch: None,
            branch_task: None,
            tips_task: None,
            catalog_task: None,
        }
    }

    /// The current state.
    pub(crate) fn state(&self) -> &LocalRepositoryState {
        &self.state
    }

    /// The comparison being prepared, while one is.
    pub(crate) fn preparing(&self) -> Option<&PreparingCommit> {
        self.preparing.as_ref()
    }

    /// The opened repository, when one is open either way.
    pub(crate) fn summary(&self) -> Option<&RepositorySummary> {
        match &self.state {
            LocalRepositoryState::Open { summary, .. } => Some(summary.as_ref()),
            _ => None,
        }
    }

    /// Whether the checkout's `HEAD` names no commit yet.
    ///
    /// The checkout can be unborn while the repository still holds history: an
    /// orphaned `HEAD` names a branch that does not exist, and the local
    /// branches and cached remote-tracking refs remain readable. The history
    /// region says "no commits yet" only when there is none to show.
    pub(crate) fn is_unborn(&self) -> bool {
        matches!(
            self.summary().map(RepositorySummary::head),
            Some(HeadState::Unborn { .. })
        )
    }

    /// Open `path` as a local repository on the background executor.
    ///
    /// Any previous repository, its history, and its prepared comparison are
    /// replaced: an answer about another repository may not stay live.
    pub(crate) fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.begin_navigation(cx);
        self.begin_request();
        // The catalog belongs to the repository and checkout, so a different
        // repository always abandons the previous read.
        self.cancel_catalog();
        let generation = self.generation;
        let summary_version = self.mutation;
        self.state = LocalRepositoryState::Opening { path: path.clone() };
        self.target = None;
        self.catalog = None;
        self.catalog_problem = None;
        self.notice = None;
        // A status line about the checkout that was open belongs to it, not to
        // the repository the user is opening now.
        self.checkout_notice = None;
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        self.open_task = Some(cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { proofread_git::open(&path) })
                .await;
            this.update(cx, |this, cx| {
                this.finish_open(generation, summary_version, opened, None, cx)
            })
            .ok();
        }));
    }

    /// Open an existing worktree of the repository already shown.
    ///
    /// The current checkout's history stays visible until the selected one is
    /// read. A checkout that cannot be opened is reported in the affected
    /// region and the previous context — history, graph, lanes, ref tips, ref
    /// scope, and cursor state — is restored: navigating must not cost the user
    /// the review they already had.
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
        // A different checkout is a different repository identity for the
        // catalog (its worktree list and heads), so its read is abandoned; the
        // previous context keeps its loaded data and restarts the read if it is
        // restored without one.
        self.cancel_catalog();
        let generation = self.generation;
        let summary_version = self.mutation;
        self.notice = None;
        cx.notify();
        self.open_task = Some(cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { proofread_git::open(&path) })
                .await;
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

    /// Inspect one ref's own history, or return to the default history.
    ///
    /// This is exploration, not checkout: the branch actually checked out keeps
    /// being reported separately, and only the walk's target changes. The
    /// previous history is restored with a notice if the ref cannot be read.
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
        let generation = self.generation;
        self.target = target.clone();
        self.notice = None;
        // The displayed history belonged to the previous target. Clearing it
        // before the new one is read makes the workspace show its own loading
        // state instead of the abandoned scope's commits.
        if let LocalRepositoryState::Open {
            history,
            graph,
            lanes,
            ref_tips,
            has_more,
            problem,
            ..
        } = &mut self.state
        {
            history.clear();
            graph.clear();
            *lanes = crate::graph::GraphLanes::new();
            ref_tips.clear();
            *has_more = true;
            *problem = None;
        }
        // The ref scope changed, but the repository and checkout did not: an
        // outstanding catalog read stays valid and is kept; if none has ever
        // succeeded, make sure one is running for this repository.
        self.ensure_catalog(cx);
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
        let requested = target.clone();
        let finished = requested.clone();
        self.page_in_flight = true;
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    proofread_git::read_history_at(
                        &path,
                        requested.as_deref(),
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

    /// Check out one existing local branch in the open checkout.
    ///
    /// The request carries the context the workspace is showing. The adapter
    /// re-reads all of it before it writes anything, so a repository that
    /// changed outside Proofread is refused rather than acted on. A branch
    /// another existing checkout already owns is not an error: that checkout is
    /// opened instead, which mutates neither.
    ///
    /// Returns why the request could not be started at all. Once it starts, its
    /// outcome is reported through [`LocalGitEvent`] and the owner keeps it
    /// running even if the browsing context is replaced.
    pub(crate) fn checkout(&mut self, tip: &RefTip, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(summary) = self.summary().cloned() else {
            return Err(self.refuse(
                "Open a repository before checking out a branch.".to_owned(),
                cx,
            ));
        };
        if let Some(running) = &self.checkout {
            let running = running.branch.clone();
            return Err(self.refuse(
                format!(
                    "`{running}` is still being checked out. Wait for it to finish before \
                     choosing another branch."
                ),
                cx,
            ));
        }
        // The command's required read-back is a single slot: a second write
        // started before the first command's actual state was recorded would
        // replace it and leave the truth about the first checkout unanswered.
        // Explicit native commands are therefore serialized until the whole
        // previous settlement is finished; ordinary navigation is not restricted.
        if let Some(pending) = &self.pending_settlement {
            let branch = pending.branch.clone();
            return Err(self.refuse(
                format!(
                    "`{branch}` has been written and its actual state is still being read. \
                     Wait for that to finish before choosing another branch."
                ),
                cx,
            ));
        }
        if tip.kind() != RefKind::LocalBranch || !tip.name().starts_with("refs/heads/") {
            let name = tip.display();
            return Err(self.refuse(
                format!(
                    "`{name}` is a cached remote-tracking ref. Only existing local branches \
                     can be checked out; opening one never creates a tracking branch."
                ),
                cx,
            ));
        }
        if matches!(summary.head(), HeadState::Branch { name } if format!("refs/heads/{name}") == tip.name())
        {
            let name = tip.display();
            return Err(self.refuse(
                format!("`{name}` is already the branch checked out here."),
                cx,
            ));
        }
        let request = CheckoutRequest::new(
            summary.path().to_path_buf(),
            summary.id().clone(),
            summary.head().clone(),
            summary.head_oid().map(str::to_owned),
            tip.name().to_owned(),
            tip.oid().to_owned(),
        );
        let branch = tip.display();
        self.begin_settlement(branch.clone());
        self.checkout = Some(RunningCheckout {
            repository: summary.id().clone(),
            checkout: CheckoutKey::of(&summary),
            path: summary.path().to_path_buf(),
            branch: branch.clone(),
            intent: self.intent,
        });
        self.checkout_notice = None;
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

    /// Record why a checkout could not even be started, and return the reason.
    fn refuse(&mut self, reason: String, cx: &mut Context<Self>) -> String {
        if let Some(summary) = self.summary() {
            self.checkout_notice = Some(CheckoutNotice {
                repository: summary.id().clone(),
                path: summary.path().to_path_buf(),
                message: reason.clone(),
            });
        }
        cx.emit(LocalGitEvent::CheckoutStatusChanged);
        cx.notify();
        reason
    }

    /// Whether a checkout is running.
    pub(crate) fn checkout_in_flight(&self) -> bool {
        self.checkout.is_some()
    }

    /// The branch a running checkout is switching to, when it belongs to the
    /// checkout on screen.
    pub(crate) fn checkout_branch(&self) -> Option<&str> {
        let running = self.checkout.as_ref()?;
        self.shows_checkout(&running.repository, &running.path)
            .then_some(running.branch.as_str())
    }

    /// What the last checkout could not do, or why a close was deferred, when
    /// it is about the checkout on screen.
    pub(crate) fn checkout_notice(&self) -> Option<&str> {
        let notice = self.checkout_notice.as_ref()?;
        self.shows_checkout(&notice.repository, &notice.path)
            .then_some(notice.message.as_str())
    }

    /// Whether the workspace is showing exactly this checkout.
    ///
    /// It is the shared repository *and* the checkout directory, which is what a
    /// checkout answer belongs to. It is deliberately not the browse intent:
    /// inspecting another ref in the same checkout does not make that
    /// checkout's own state somebody else's answer.
    fn shows_checkout(&self, repository: &RepositoryId, path: &std::path::Path) -> bool {
        self.summary()
            .is_some_and(|summary| summary.id() == repository && summary.path() == path)
    }

    /// Take ownership of the settlement the command about to start will need.
    fn begin_settlement(&mut self, branch: String) {
        self.next_checkout_operation = self.next_checkout_operation.wrapping_add(1);
        self.pending_settlement = Some(PendingSettlement {
            operation: CheckoutOperation(self.next_checkout_operation),
            branch,
            handoff_generation: None,
        });
    }

    /// Release the owned settlement, whatever its outcome, and say so.
    ///
    /// Emitted unconditionally: the caller may be recording that the checkout is
    /// not the one on screen, or that it could not be read at all. A deferred
    /// normal close is waiting for this answer, not for a displayed status line.
    fn settle_owned_checkout(&mut self, operation: CheckoutOperation, cx: &mut Context<Self>) {
        if self
            .pending_settlement
            .as_ref()
            .is_some_and(|pending| pending.operation == operation)
        {
            self.pending_settlement = None;
            cx.emit(LocalGitEvent::CheckoutSettled);
        }
    }

    /// Whether the window must stay open for this controller's checkout command.
    ///
    /// The raw write and the settlement after it are one command from the
    /// reviewer's point of view, so both defer a normal close and the workspace
    /// says which half is outstanding. Nothing is displayed as "writing" once the
    /// write is done.
    pub(crate) fn close_blocked_by_owned_operation(&mut self, cx: &mut Context<Self>) -> bool {
        if self.checkout.is_some() {
            return self.close_blocked_by_checkout(cx);
        }
        let Some(pending) = &self.pending_settlement else {
            return false;
        };
        let branch = pending.branch.clone();
        let (repository, path) = match self.summary() {
            Some(summary) => (summary.id().clone(), summary.path().to_path_buf()),
            None => return true,
        };
        self.checkout_notice = Some(CheckoutNotice {
            repository,
            path,
            message: format!(
                "Finishing the checkout of `{branch}`: its actual state is still being read. \
                 The window stays open until it is known."
            ),
        });
        cx.emit(LocalGitEvent::CheckoutStatusChanged);
        cx.notify();
        true
    }

    /// Stop a window close while a checkout is running.
    ///
    /// A checkout that has started writing cannot be abandoned by dropping the
    /// browsing task or the window it was requested from, so the normal close is
    /// vetoed and the workspace says why. Forced quit, a crash, or power loss
    /// are outside what an in-process application can promise.
    pub(crate) fn close_blocked_by_checkout(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(running) = &self.checkout else {
            return false;
        };
        self.checkout_notice = Some(CheckoutNotice {
            repository: running.repository.clone(),
            path: running.path.clone(),
            message: format!(
                "Checking out `{}` is still running. The window stays open until it finishes.",
                running.branch
            ),
        });
        cx.emit(LocalGitEvent::CheckoutStatusChanged);
        cx.notify();
        true
    }

    fn finish_checkout(&mut self, outcome: CheckoutOutcome, cx: &mut Context<Self>) {
        let Some(written) = self.checkout.take() else {
            return;
        };
        self.checkout_task = None;
        // Two different questions, asked separately. "Is this the checkout the
        // answer belongs to?" decides whether the workspace may be told anything
        // at all. "Did the reviewer ask for something newer?" decides only
        // whether this answer may *navigate* them; it never suppresses the truth
        // about the checkout they are still looking at.
        let operation = self
            .pending_settlement
            .as_ref()
            .map(|pending| pending.operation);
        let same_checkout = self.shows_checkout(&written.repository, &written.path);
        let same_intent = self.intent == written.intent;
        let occupied = match &outcome {
            CheckoutOutcome::Occupied { path, name, .. } => Some((path.clone(), name.clone())),
            _ => None,
        };
        if let Some((owner, name)) = occupied {
            if same_checkout {
                if same_intent {
                    // Nobody has asked for anything else, so the checkout that
                    // owns the branch is opened — a read-only navigation that
                    // happens before any working-tree gate.
                    let before = self.generation;
                    self.switch_worktree(owner.clone(), name, cx);
                    if self.generation != before
                        && let Some(pending) = &mut self.pending_settlement
                    {
                        pending.handoff_generation = Some(self.generation);
                        self.checkout_notice =
                            self.notice_for(&written.repository, &owner, outcome.explanation());
                        cx.emit(LocalGitEvent::CheckoutStatusChanged);
                        return;
                    }
                    self.checkout_notice =
                        self.notice_for(&written.repository, &owner, outcome.explanation());
                } else {
                    // The reviewer is reading something else in this same
                    // checkout. Overriding that would be the hijack this guard
                    // exists to prevent, but the explicit command must not
                    // vanish without an answer either.
                    self.checkout_notice = self.notice_for(
                        &written.repository,
                        &written.path,
                        Some(format!(
                            "`{}` is already checked out in `{name}`, so nothing was switched. \
                             That checkout was not opened because you are inspecting something \
                             else here; open it from the worktree picker when you are ready.",
                            written.branch
                        )),
                    );
                }
            }
            // Nothing is going to be opened, so this command has nothing left to
            // settle.
            if let Some(operation) = operation {
                self.settle_owned_checkout(operation, cx);
            }
            cx.emit(LocalGitEvent::CheckoutStatusChanged);
            return;
        }
        // Success or failure, the checkout's own state is read back and
        // recorded, unconditionally: the record is this write's own truth and it
        // is what makes a stale landing read adopt the new branch. What may then
        // be *shown* or *navigated* is decided later, inside the read, from the
        // native identity and ownership it returns — never from what happened to
        // be displayed when the write finished.
        self.refresh_checkout(written.clone(), cx);
        // The re-read clears the status line; what the checkout could not do is
        // stated afterwards, tied to its own checkout so it is only shown beside
        // the state it describes.
        self.checkout_notice =
            self.notice_for(&written.repository, &written.path, outcome.explanation());
        cx.emit(LocalGitEvent::CheckoutStatusChanged);
    }

    /// Record what a write's read-back found, before anything is shown.
    ///
    /// Both truths are stamped the same way: a checkout that could not be read is
    /// as much a fact about this write as the branch it landed on, and an older
    /// read must not be able to present the previous, healthy looking state as
    /// current after it.
    fn record_readback(&mut self, readback: FreshReadback) -> FreshReadback {
        self.mutation = self.mutation.wrapping_add(1);
        let version = self.mutation;
        let stamped = match readback {
            FreshReadback::Summary {
                checkout, summary, ..
            } => FreshReadback::Summary {
                version,
                checkout,
                summary,
            },
            FreshReadback::Unavailable {
                checkout,
                path,
                problem,
                ..
            } => FreshReadback::Unavailable {
                version,
                checkout,
                path,
                problem,
            },
        };
        self.fresh = Some(stamped.clone());
        stamped
    }

    /// Prefer the newest post-write summary over what a read captured earlier.
    ///
    /// A read can outlive the write it overlapped: it captured the checkout's
    /// `HEAD` before the write published the new branch. Only the *branch fact*
    /// is replaced here — the rows a read supplies are left to that read, and a
    /// read that started at or after the recorded truth clears the record and
    /// speaks for itself.
    fn adopt_summary(&mut self, started: u64, state: &mut LocalRepositoryState) {
        let LocalRepositoryState::Open { summary, .. } = state else {
            return;
        };
        let (adopt, clear) = adopt_fresh(started, self.fresh.as_ref(), summary);
        match adopt {
            Some(FreshReadback::Summary { summary: fresh, .. }) => **summary = fresh,
            Some(FreshReadback::Unavailable { path, problem, .. }) => {
                // The checkout the write found unreadable is this one, and this
                // read is older than that finding: it may not present a healthy
                // branch or a comparison for a state that is not known to exist.
                *state = LocalRepositoryState::Failed { path, problem };
            }
            None if clear => self.fresh = None,
            None => {}
        }
    }

    /// A status line about one checkout, when there is something to say.
    fn notice_for(
        &self,
        repository: &RepositoryId,
        path: &std::path::Path,
        message: Option<String>,
    ) -> Option<CheckoutNotice> {
        message.map(|message| CheckoutNotice {
            repository: repository.clone(),
            path: path.to_path_buf(),
            message,
        })
    }

    /// Read a written checkout's actual state back into the workspace.
    ///
    /// The write changed this checkout's `HEAD`, index, and working files, so
    /// every fact derived from them is stale: the branch label, the working-tree
    /// status, and the rows of the scope being read. The reviewer's own browse
    /// intent is *not* stale, so the scope they chose is what is read again
    /// instead of being reset, and the selection and scroll position are left to
    /// the workspace to keep when they still resolve.
    ///
    /// Any read already in flight describes the checkout before the write. It is
    /// superseded here rather than raced: the refresh reads the same scope from
    /// the state on disk, so its rows are the current ones.
    fn refresh_checkout(&mut self, written: RunningCheckout, cx: &mut Context<Self>) {
        // The checkout the write belongs to, never the one on screen: the truth
        // must be recorded even when the workspace is showing an `Opening` state
        // with no summary yet, or another repository entirely.
        let path = written.path.clone();
        let scope = self.target.clone();
        // A write's truth may never cancel a request the reviewer made after
        // asking for it. Only when nobody has asked for anything newer is it
        // allowed to supersede the reads that describe the checkout before the
        // write.
        let announce = write_may_supersede(written.intent, self.intent);
        if announce {
            self.begin_request();
        }
        let generation = self.generation;
        let repository = written.repository.clone();
        let written_key = written.checkout.clone();
        let written_path = written.path.clone();
        let operation = self
            .pending_settlement
            .as_ref()
            .map(|pending| pending.operation);
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (opened, page) = cx
                .background_spawn(async move {
                    let opened = proofread_git::open(&path);
                    // A checkout whose `HEAD` cannot be read has nothing to list;
                    // the caller reports why instead of inventing rows.
                    let page = match &opened {
                        RepositoryOpen::Ready(_) | RepositoryOpen::Unborn(_) => {
                            Some(proofread_git::read_history_at(
                                &path,
                                scope.as_deref(),
                                None,
                                HISTORY_PAGE_SIZE,
                            ))
                        }
                        _ => None,
                    };
                    (opened, page)
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_refresh(
                    generation,
                    announce,
                    repository,
                    written_key,
                    written_path,
                    opened,
                    page,
                    cx,
                );
                // Truth is stamped and display decisions have finished, even
                // when this checkout is no longer on screen or is unreadable.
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
        announce: bool,
        repository: RepositoryId,
        checkout: CheckoutKey,
        path: PathBuf,
        opened: RepositoryOpen,
        page: Option<Result<proofread_git::HistoryPage, proofread_git::Problem>>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_task = None;
        // The write's own read is the newest truth about this checkout, whatever
        // is on screen when it lands — including the truth that it cannot be read
        // at all. It is recorded before any question of display, so a later
        // landing read of an older state cannot revive a branch that is no longer
        // known to exist.
        let readback = match opened {
            RepositoryOpen::Ready(summary) | RepositoryOpen::Unborn(summary) => {
                let key = CheckoutKey::of(&summary);
                if key == checkout {
                    FreshReadback::Summary {
                        version: 0,
                        checkout: key,
                        summary,
                    }
                } else {
                    // The written checkout's path now belongs to something else.
                    // The old owner is not paired with this repository's summary;
                    // it is known to be gone, which is the conservative truth.
                    FreshReadback::Unavailable {
                        version: 0,
                        checkout: checkout.clone(),
                        path: summary.path().to_path_buf(),
                        problem: "This checkout no longer belongs to the repository that was \
                                  written, so its state is unknown. Read the repository again."
                            .to_owned(),
                    }
                }
            }
            RepositoryOpen::Unusable { path, problem } => FreshReadback::Unavailable {
                version: 0,
                checkout: checkout.clone(),
                path,
                problem,
            },
            _ => return,
        };
        let readback = self.record_readback(readback);
        let (summary, unavailable) = match readback {
            FreshReadback::Summary { summary, .. } => (Some(summary), None),
            FreshReadback::Unavailable { path, problem, .. } => (None, Some((path, problem))),
        };
        let Some(summary) = summary else {
            // The checkout cannot be read. If it is the one on screen, it is shown
            // as unreadable rather than as the last healthy state; if it is not,
            // the record waits for that read and nothing is shown differently.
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
        // Not the checkout on screen: the reviewer is elsewhere, or this same
        // checkout is being opened again. Nothing is displayed differently, and
        // the truth waits for that read to adopt it.
        if !self.shows_checkout(&repository, &path) {
            // The truth is recorded; it waits for a read that shows this checkout.
            cx.emit(LocalGitEvent::CheckoutStatusChanged);
            cx.notify();
            return;
        }
        if generation != self.generation {
            // A newer read owns the rows now. The branch fact is still this
            // write's, so only it is applied.
            if let LocalRepositoryState::Open { summary: shown, .. } = &mut self.state {
                **shown = summary;
            }
            cx.emit(LocalGitEvent::CheckoutStatusChanged);
            cx.notify();
            return;
        }
        let (history, graph, lanes, ref_tips, has_more, problem) = match page {
            Some(Ok(page)) => {
                let mut history = Vec::new();
                let mut graph = Vec::new();
                let mut lanes = first_lanes(&summary, page.ref_tips(), self.target.as_deref());
                for entry in page.entries() {
                    graph.push(lanes.push(entry.oid(), entry.parents()));
                    history.push(entry.clone());
                }
                (
                    history,
                    graph,
                    lanes,
                    page.ref_tips().to_vec(),
                    page.has_more(),
                    None,
                )
            }
            Some(Err(failure)) => (
                Vec::new(),
                Vec::new(),
                GraphLanes::new(),
                Vec::new(),
                false,
                Some(failure.message().to_owned()),
            ),
            None => (
                Vec::new(),
                Vec::new(),
                GraphLanes::new(),
                Vec::new(),
                false,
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
            problem,
        };
        // The checkout list describes this checkout's own `HEAD` too, so it is
        // re-read rather than left describing the branch that was checked out
        // before.
        self.cancel_catalog();
        if announce {
            // The comparison the workspace was showing was prepared from the
            // context this refresh replaced, so the workspace is told to keep
            // what still resolves and re-read the rest.
            cx.emit(LocalGitEvent::CheckoutFinished);
        }
        cx.emit(LocalGitEvent::RepositoryChanged);
        // The written checkout's actual state is recorded and shown; the command
        // this workspace owned is settled.
        self.load_catalog(cx);
        cx.notify();
    }

    /// Record that the user asked for a different context.
    ///
    /// A status line described the checkout that was showing, so it belongs to
    /// that context and is not carried into the one the user chose.
    fn begin_navigation(&mut self, cx: &mut Context<Self>) {
        self.intent = self.intent.wrapping_add(1);
        self.checkout_notice = None;
        // Only an already-started read-only handoff can be canceled. A raw
        // write or required read-back keeps its owner through newer navigation.
        if let Some(operation) = self
            .pending_settlement
            .as_ref()
            .filter(|pending| pending.handoff_generation.is_some())
            .map(|pending| pending.operation)
        {
            self.settle_owned_checkout(operation, cx);
        }
    }

    /// Cancel every in-flight request and start a new generation.
    ///
    /// A cancelled page task will never report, so the page guard is cleared
    /// here: leaving it set would refuse the next page for ever.
    fn begin_request(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.preparing = None;
        self.commit_task = None;
        self.preparing_branch = None;
        self.branch_task = None;
        self.history_task = None;
        // Catalog reads are owned by the repository/checkout, not by a ref
        // scope, so they survive a scope change (see `catalog_context`).
        self.page_in_flight = false;
    }

    /// The context a navigation request may restore if it fails.
    fn previous_context(&self) -> PreviousContext {
        PreviousContext {
            state: self.state.clone(),
            summary_version: self.mutation,
            target: self.target.clone(),
            catalog: self.catalog.clone(),
            catalog_problem: self.catalog_problem.clone(),
        }
    }

    /// Restore a context whose replacement failed, in full.
    fn restore(&mut self, previous: PreviousContext) {
        let mut state = previous.state;
        self.adopt_summary(previous.summary_version, &mut state);
        self.state = state;
        self.target = previous.target;
        self.catalog = previous.catalog;
        self.catalog_problem = previous.catalog_problem;
        // The previous context's page, if any, was cancelled with the request
        // that was abandoned; nothing is in flight for it any more.
        self.page_in_flight = false;
        self.history_task = None;
    }

    /// The identity of the context the workspace should display.
    ///
    /// It combines the shared repository, the active checkout, and the ref scope
    /// being inspected: a history page arriving for another one of these must
    /// not re-enter or clear the workspace's source.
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

    /// The full name of the ref whose history is being inspected, if any.
    pub(crate) fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// The open repository's existing worktrees and refs, when read.
    pub(crate) fn catalog(&self) -> Option<&NavigationCatalog> {
        self.catalog.as_ref()
    }

    /// Why the worktree/ref catalog could not be read, when it could not.
    pub(crate) fn catalog_problem(&self) -> Option<&str> {
        self.catalog_problem.as_deref()
    }

    /// Why the last navigation attempt failed, while the context stays usable.
    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Repositories visited recently, most recent first.
    pub(crate) fn repositories(&self) -> &[KnownRepository] {
        &self.repositories
    }

    /// Offer repositories a previous run visited, behind this session's own.
    ///
    /// Seeding is navigation memory only: it never opens anything by itself and
    /// never claims which checkout or branch is current. An entry the session
    /// already lists keeps its place.
    pub(crate) fn seed_repositories(&mut self, entries: impl IntoIterator<Item = KnownRepository>) {
        for entry in entries {
            if self
                .repositories
                .iter()
                .any(|known| known.path == entry.path)
            {
                continue;
            }
            self.repositories.push(entry);
        }
        self.repositories.truncate(MAX_KNOWN_REPOSITORIES);
    }

    /// Retain the opened repository state while another source is shown.
    ///
    /// Closing the workspace's view of a repository cancels its preparation, so
    /// no comparison may arrive after the workspace stopped showing it.
    pub(crate) fn leave(&mut self, cx: &mut Context<Self>) {
        self.preparing = None;
        self.commit_task = None;
        self.preparing_branch = None;
        self.branch_task = None;
        cx.notify();
    }

    /// Abandon the commit comparison being prepared, if one is.
    ///
    /// A reviewer who moves to a branch comparison no longer wants the commit
    /// they left; its late answer would be dropped by the workspace anyway, and
    /// this stops the work instead of finishing it for nobody.
    pub(crate) fn cancel_commit(&mut self) {
        self.preparing = None;
        self.commit_task = None;
    }

    /// Abandon the branch comparison being prepared, if one is.
    pub(crate) fn cancel_branch(&mut self) {
        self.preparing_branch = None;
        self.branch_task = None;
    }

    /// Prepare one branch comparison of the open repository.
    ///
    /// Both sides of `request` are already pinned, so the read needs nothing
    /// from the history pages and a branch that moves meanwhile cannot change
    /// the answer. Like a commit comparison, a result for an abandoned request
    /// or an older repository context is dropped when it arrives.
    ///
    /// Returns why the request could not be started.
    pub(crate) fn request_branch(
        &mut self,
        request: BranchRequest,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            self.cancel_branch();
            return Err("No repository is open, so the branches cannot be compared.".to_owned());
        };
        let generation = self.generation;
        let tools = Arc::clone(&self.tools);
        let requested = request.clone();
        self.preparing_branch = Some(request.clone());
        self.branch_task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    let review = proofread_git::read_branch_comparison(&path, &request)
                        .map_err(|problem| problem.message().to_owned())?;
                    let presentation =
                        ComparisonPresentation::prepare(review.comparison(), &tools)?;
                    Ok::<_, String>((review, presentation))
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_branch(generation, requested, prepared, cx)
            })
            .ok();
        }));
        Ok(())
    }

    /// Look up where the names a branch review was pinned from point now.
    ///
    /// It reads references and the commit graph on the background executor and
    /// writes nothing: no ref, index or working file is touched. A lookup that
    /// is still running when another starts is replaced, and an answer for an
    /// older repository context is dropped.
    pub(crate) fn check_tips(
        &mut self,
        base: PinnedRevision,
        head: PinnedRevision,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            return Err("No repository is open, so the branches cannot be looked up.".to_owned());
        };
        let generation = self.generation;
        let (asked_base, asked_head) = (base.clone(), head.clone());
        self.tips_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    proofread_git::check_branch_tips(&path, &base, &head)
                        .map_err(|problem| problem.message().to_owned())
                })
                .await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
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
        generation: u64,
        requested: BranchRequest,
        prepared: Result<(BranchComparison, ComparisonPresentation), String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation || self.preparing_branch.as_ref() != Some(&requested) {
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
        let operation = self
            .pending_settlement
            .as_ref()
            .filter(|pending| pending.handoff_generation == Some(generation))
            .map(|pending| pending.operation);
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
        if generation != self.generation {
            // A newer navigation owns the context now; the handoff this command
            // would have opened is no longer this workspace's to wait for.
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
                    // The handoff could not be opened; the command is answered.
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
                problem: None,
            },
            // A checkout whose `HEAD` is unborn is still opened: its other refs
            // may hold history that the workspace can show.
            RepositoryOpen::Unborn(summary) => LocalRepositoryState::Open {
                summary: Box::new(summary),
                history: Vec::new(),
                graph: Vec::new(),
                lanes: GraphLanes::new(),
                ref_tips: Vec::new(),
                has_more: true,
                problem: None,
            },
            RepositoryOpen::Unusable { path, problem } => {
                LocalRepositoryState::Failed { path, problem }
            }
            _ => return,
        };
        // This read started before any write it can describe, so the newest
        // summary a write read back wins over the branch this read captured.
        self.adopt_summary(summary_version, &mut state);
        self.state = state;
        // A worktree selection must stay inside the repository the user was
        // reviewing. The path can be replaced by an unrelated repository between
        // the catalog read and this open; committing it would silently move the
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
        // The owned handoff landed: its actual context is committed and shown.
        cx.notify();
        if matches!(self.state, LocalRepositoryState::Open { .. }) {
            self.load_more(cx);
        }
        self.load_catalog(cx);
    }

    /// Record the repository a user can return to.
    fn remember_repository(&mut self) {
        let Some(summary) = self.summary() else {
            return;
        };
        let repository = summary.id().as_str().to_owned();
        let path = summary.path().to_path_buf();
        let name = summary.repository_name();
        self.repositories.retain(|entry| entry.path != path);
        self.repositories
            .insert(0, KnownRepository::new(repository, name, path));
        self.repositories.truncate(MAX_KNOWN_REPOSITORIES);
    }

    /// The repository + checkout the displayed context belongs to.
    ///
    /// It is the identity a catalog read is validated against: two ref scopes of
    /// one checkout share it, so changing scope never invalidates the catalog.
    fn repository_key(&self) -> Option<String> {
        self.summary()
            .map(|summary| format!("{}|{}", summary.id(), summary.path().display()))
    }

    /// Abandon a catalog read because the repository or checkout was replaced.
    fn cancel_catalog(&mut self) {
        self.catalog_task = None;
        self.catalog_context = None;
    }

    /// Start a catalog read when this repository has none and none is running.
    ///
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

    /// Read the branches and worktrees again, because a chooser is about to
    /// list them and the repository may have gained some since it was opened.
    /// What is listed meanwhile stays until the read answers. The read only
    /// looks refs up: it touches no working tree, index or ref.
    pub(crate) fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, LocalRepositoryState::Open { .. }) {
            self.load_catalog(cx);
        }
    }

    /// Read the open repository's existing worktrees and refs.
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.summary().map(|summary| summary.path().to_path_buf()) else {
            return;
        };
        let Some(context) = self.repository_key() else {
            return;
        };
        if self.catalog_task.is_some() {
            return;
        }
        self.catalog_context = Some(context.clone());
        self.catalog_task = Some(cx.spawn(async move |this, cx| {
            let catalog = cx
                .background_spawn(async move { proofread_git::read_navigation(&path) })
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
        // A read may only describe the repository and checkout still shown. The
        // ref scope is deliberately not part of this check.
        if self.catalog_context.as_deref() != Some(context.as_str())
            || self.repository_key().as_deref() != Some(context.as_str())
        {
            return;
        }
        self.catalog_task = None;
        match catalog {
            Ok(catalog) => {
                self.catalog_problem = catalog.problem().map(str::to_owned);
                self.catalog = Some(catalog);
            }
            Err(problem) => {
                self.catalog = None;
                self.catalog_problem = Some(problem.message().to_owned());
            }
        }
        cx.emit(LocalGitEvent::RepositoryChanged);
        cx.notify();
    }

    /// Read the next bounded page of history.
    pub(crate) fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.page_in_flight {
            return;
        }
        let (path, after, target) = match &self.state {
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
                )
            }
            _ => return,
        };
        let generation = self.generation;
        self.page_in_flight = true;
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    proofread_git::read_history_at(
                        &path,
                        target.as_deref(),
                        after.as_deref(),
                        HISTORY_PAGE_SIZE,
                    )
                })
                .await;
            this.update(cx, |this, cx| this.finish_history(generation, page, cx))
                .ok();
        }));
    }

    fn finish_history(
        &mut self,
        generation: u64,
        page: Result<proofread_git::HistoryPage, proofread_git::Problem>,
        cx: &mut Context<Self>,
    ) {
        // A stale answer must not release the guard of the page that replaced
        // it; only the request that is still current may do that.
        if generation != self.generation {
            return;
        }
        self.page_in_flight = false;
        let LocalRepositoryState::Open {
            summary,
            history,
            graph,
            lanes,
            ref_tips,
            has_more,
            problem,
        } = &mut self.state
        else {
            return;
        };
        match page {
            Ok(page) => {
                if history.is_empty() {
                    *lanes = first_lanes(summary, page.ref_tips(), self.target.as_deref());
                }
                // The lane model is carried across pages: each commit's row is
                // decided by the rows above it, so the edge that enters this
                // page was already decided when the previous page was read.
                for entry in page.entries() {
                    graph.push(lanes.push(entry.oid(), entry.parents()));
                    history.push(entry.clone());
                }
                *ref_tips = page.ref_tips().to_vec();
                *has_more = page.has_more();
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

    /// Apply the first page of an inspected ref scope, or restore the prior
    /// context in full.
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
        if generation != self.generation || self.target != requested {
            return;
        }
        self.page_in_flight = false;
        match page {
            Ok(page) => {
                let LocalRepositoryState::Open {
                    history,
                    graph,
                    lanes,
                    ref_tips,
                    has_more,
                    problem,
                    ..
                } = &mut self.state
                else {
                    return;
                };
                history.clear();
                graph.clear();
                *lanes = crate::graph::GraphLanes::new();
                ref_tips.clear();
                for entry in page.entries() {
                    graph.push(lanes.push(entry.oid(), entry.parents()));
                    history.push(entry.clone());
                }
                *ref_tips = page.ref_tips().to_vec();
                *has_more = page.has_more();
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

    /// Prepare one commit's comparison if it is part of the read history.
    ///
    /// The request carries the current generation; a result for another
    /// repository or an abandoned request is refused when it arrives.
    ///
    /// Returns why the request could not be started: no repository is open, or
    /// the comparison is not a commit of the history read so far. The caller
    /// reports that reason instead of leaving the detail region waiting for a
    /// result no request will ever produce.
    pub(crate) fn request_commit(
        &mut self,
        commit: &ComparisonId,
        base: ComparisonBase,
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
        let generation = self.generation;
        let requested = PreparingCommit {
            commit: commit.clone(),
            base: base.clone(),
        };
        let tools = Arc::clone(&self.tools);
        self.preparing = Some(requested.clone());
        self.commit_task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    // The commit's own facts are read first: they are what let
                    // the workspace name the commit and offer its real parents
                    // even when the chosen baseline cannot be read.
                    let description = proofread_git::describe_commit(&path, &oid)
                        .map_err(|problem| (None, problem.message().to_owned()))?;
                    let review = proofread_git::read_commit_based(&path, &oid, &base).map_err(
                        |problem| {
                            (
                                Some(Box::new(description.clone())),
                                problem.message().to_owned(),
                            )
                        },
                    )?;
                    let presentation = ComparisonPresentation::prepare(review.comparison(), &tools)
                        .map_err(|message| (Some(Box::new(description)), message))?;
                    Ok::<_, PreparationFailure>((review, presentation))
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_commit(generation, requested, prepared, cx)
            })
            .ok();
        }));
        Ok(())
    }

    fn finish_commit(
        &mut self,
        generation: u64,
        requested: PreparingCommit,
        prepared: Result<PreparedComparison, PreparationFailure>,
        cx: &mut Context<Self>,
    ) {
        // The whole request is compared, not just the commit: a late answer for
        // a parent the user has already replaced is dropped, exactly like an
        // answer for another commit.
        if generation != self.generation || self.preparing.as_ref() != Some(&requested) {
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

    /// The history rows read so far, newest first.
    pub(crate) fn history_entries(&self) -> &[HistoryEntry] {
        match &self.state {
            LocalRepositoryState::Open { history, .. } => history,
            _ => &[],
        }
    }

    /// The graph rows read so far, one per history entry, in the same order.
    pub(crate) fn graph_rows(&self) -> &[GraphRow] {
        match &self.state {
            LocalRepositoryState::Open { graph, .. } => graph,
            _ => &[],
        }
    }

    /// Every reference the repository holds, as of the last page read.
    ///
    /// The full name is the reference's identity; the short name is what a row
    /// or the chrome band shows.
    pub(crate) fn ref_tips(&self) -> &[RefTip] {
        match &self.state {
            LocalRepositoryState::Open { ref_tips, .. } => ref_tips,
            _ => &[],
        }
    }

    /// Whether commits remain on disk after the pages read so far.
    pub(crate) fn has_more(&self) -> bool {
        match &self.state {
            LocalRepositoryState::Open { has_more, .. } => *has_more,
            _ => false,
        }
    }
}

impl EventEmitter<LocalGitEvent> for LocalGit {}

/// The lane model for a history's first page: the default history holds its
/// leftmost lane for the commit the checkout stands on, so that line runs down
/// the left edge; an inspected ref's history starts at that ref's own tip.
fn first_lanes(summary: &RepositorySummary, tips: &[RefTip], target: Option<&str>) -> GraphLanes {
    if target.is_some() {
        return GraphLanes::new();
    }
    let Some(checked_out) = checked_out_ref(summary.head()) else {
        return GraphLanes::new();
    };
    tips.iter()
        .find(|tip| tip.name() == checked_out)
        .map_or_else(GraphLanes::new, |tip| GraphLanes::with_trunk(tip.oid()))
}

/// The full name of the ref the checkout stands on, as a history row's refs
/// name it: its branch, or `HEAD` when detached. An unborn branch names no
/// commit, so none.
pub(crate) fn checked_out_ref(head: &HeadState) -> Option<String> {
    match head {
        HeadState::Branch { name } => Some(format!("refs/heads/{name}")),
        HeadState::Detached { .. } => Some("HEAD".to_owned()),
        _ => None,
    }
}

/// A short statement of what `HEAD` names, for the chrome band.
///
/// The checkout's branch is shown beside — never instead of — the repository's
/// own identity: inspecting a repository is not the same question as which
/// branch is checked out. Worktree and ref pickers arrive with ticket 11.
pub(crate) fn head_label(head: &HeadState) -> String {
    match head {
        HeadState::Branch { name } => format!("branch {name}"),
        HeadState::Detached { short_oid } => format!("detached at {short_oid}"),
        HeadState::Unborn { branch: Some(name) } => format!("unborn {name}"),
        HeadState::Unborn { branch: None } => "unborn".to_owned(),
        _ => "head unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::ComparisonTools;

    /// Supplemental production-coordinator policy: the UI tests exercise real
    /// native handoffs, but cannot pin a canceled callback's delivery ordering.
    /// Use a real native open DTO, not a substitute backend or state machine.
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
                local.begin_settlement("old".to_owned());
                let generation = local.generation;
                let pending = local.pending_settlement.as_mut().expect("an owned command");
                pending.handoff_generation = Some(generation);
                let operation = pending.operation;
                local.begin_navigation(cx);
                local.begin_request();
                assert!(
                    local.pending_settlement.is_none(),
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
                local.begin_settlement("current".to_owned());
                let current = local
                    .pending_settlement
                    .as_ref()
                    .expect("the new command")
                    .operation;
                local.finish_open(old_generation, 0, RepositoryOpen::Ready(before), None, cx);
                local.settle_owned_checkout(old_operation, cx);
                assert_eq!(
                    local
                        .pending_settlement
                        .as_ref()
                        .map(|pending| pending.operation),
                    Some(current),
                    "an old callback cannot release a newer owner"
                );
                local.begin_navigation(cx);
                assert_eq!(
                    local
                        .pending_settlement
                        .as_ref()
                        .map(|pending| pending.operation),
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

    /// Focused async-owner invariant (supplemental to the production UI seam).
    ///
    /// A catalog read describes the repository and its checkouts, not the ref
    /// scope, so a scope change while it is in flight must neither cancel it nor
    /// leave the workspace without a catalog for ever. The production UI cannot
    /// deterministically pin that ordering, so this test stages a read in flight
    /// on the owner itself and changes the scope immediately.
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

        // Wait for the repository and its first history page.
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

        // Stage the exact race: a fresh catalog read is in flight when the ref
        // scope changes.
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

    /// The summary a real checkout produced, opened through the production
    /// adapter, before and after an actual write.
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

    /// Supplemental regression: the producer, not only the consumer.
    ///
    /// A finished write must record the checkout's actual branch even while the
    /// workspace shows no summary at all (the reviewer reopened the same path),
    /// and the landing read must show that branch. This is the wiring the pure
    /// helpers cannot prove: a record that is never produced makes correct
    /// adoption useless.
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
        // The reviewer reopens the very same checkout, so nothing is displayed
        // while the write finishes.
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
                .fresh
                .as_ref()
                .expect("the write recorded its actual branch")
            {
                FreshReadback::Summary { summary, .. } => summary.clone(),
                _ => panic!("the write recorded a summary, not an unavailable state"),
            };
            assert_eq!(
                CheckoutKey::of(&fresh),
                CheckoutKey::of(local.summary().expect("a summary")),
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

    /// The summary an adoption produced, when it produced one.
    fn adopted(adopt: Option<FreshReadback>) -> Option<RepositorySummary> {
        match adopt {
            Some(FreshReadback::Summary { summary, .. }) => Some(summary),
            _ => None,
        }
    }

    /// The reference kind whose tip is the checkout's own `HEAD`.
    fn head_kind() -> proofread_git::RefKind {
        proofread_git::RefKind::Head
    }

    /// Supplemental regression: a read-back failure is recorded as the newest
    /// truth, so an older healthy state cannot be presented as current.
    ///
    /// Real native data on both sides: a healthy summary from a real open, then a
    /// real `RepositoryOpen::Unusable` after the fixture's Git directory is moved
    /// aside (bytes retained), driven through the production producer entry.
    #[gpui_kit::test]
    fn a_read_back_failure_is_recorded_and_older_health_cannot_replace_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (dir, before, _after) = real_summaries();
        let path = before.path().to_path_buf();
        let key = CheckoutKey::of(&before);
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
        let started = cx.update(|cx| local.read(cx).mutation);
        // Real external damage: the Git directory is moved aside, bytes kept.
        let gitdir = dir.path().join(".git");
        let retained = dir.path().join("git-retained");
        std::fs::rename(&gitdir, &retained).expect("move the Git directory aside");
        let unusable = proofread_git::open(&path);
        let problem = match &unusable {
            RepositoryOpen::Unusable { problem, .. } => problem.clone(),
            other => panic!("the damaged fixture must be unusable: {other:?}"),
        };

        // The same checkout is being reopened, so nothing is on screen when the
        // read-back fails; the failure is still the write's recorded truth.
        cx.update(|cx| local.update(cx, |local, cx| local.open(path.clone(), cx)));
        let generation = cx.update(|cx| local.read(cx).generation);
        assert!(
            cx.update(|cx| {
                matches!(local.read(cx).state(), LocalRepositoryState::Opening { .. })
            }),
            "nothing is displayed when the read-back fails"
        );

        // The production producer entry records what the read-back found.
        cx.update(|cx| {
            local.update(cx, |local, cx| {
                local.finish_refresh(
                    generation,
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
            let record = local.fresh.as_ref().expect("the failure is recorded");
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

        // An older healthy read of that same checkout lands afterwards: it may
        // not put the healthy branch back.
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

        // Another checkout is not poisoned by this one's failure.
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
            let (adopt, clear) = adopt_fresh(started, local.fresh.as_ref(), &other);
            assert!(
                adopt.is_none() && !clear,
                "another repository's read neither adopts nor spends this record"
            );
        });

        // After repair, a new read is allowed to speak for itself.
        std::fs::rename(&retained, &gitdir).expect("restore the Git directory");
        let repaired = proofread_git::open(&path)
            .summary()
            .expect("the repaired repository opens")
            .clone();
        let newer = cx.update(|cx| local.read(cx).mutation);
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

    /// Supplemental regression: the *production* decision about superseding
    /// reads, which a newer navigation must survive.
    ///
    /// It pins the policy the UI test cannot force: the UI proves the end state
    /// in the ordering the harness produces, while this pins the branch that
    /// ordering hides. Removing the newer-intent guard (the old unconditional
    /// supersede) makes this fail.
    #[test]
    fn a_write_supersedes_reads_only_when_nothing_newer_was_asked_for() {
        assert!(
            write_may_supersede(7, 7),
            "a write may supersede reads when the reviewer asked for nothing newer"
        );
        assert!(
            !write_may_supersede(7, 8),
            "a write must not supersede a request the reviewer made after it"
        );
        assert!(
            !write_may_supersede(7, 7 + 5),
            "several newer requests still mean the newest one wins"
        );
    }

    /// Supplemental regression: a read that started before the write adopts the
    /// summary the write read back, from real Git state on both sides.
    ///
    /// Ignoring the recorded version — the pre-write-summary rollback — makes
    /// this fail.
    #[test]
    fn a_read_that_started_before_the_write_adopts_what_the_write_read_back() {
        let (_dir, before, after) = real_summaries();
        assert!(
            !CheckoutKey::of(&before).repository.as_str().is_empty(),
            "the fixture has a repository identity"
        );
        assert_eq!(
            CheckoutKey::of(&before),
            CheckoutKey::of(&after),
            "both summaries describe the same checkout"
        );
        let fresh = FreshReadback::Summary {
            version: 3,
            checkout: CheckoutKey::of(&after),
            summary: after.clone(),
        };
        // The read captured `before` at version 2, before the write published
        // version 3.
        let (adopt, clear) = adopt_fresh(2, Some(&fresh), &before);
        assert_eq!(
            adopted(adopt.clone()).as_ref().map(RepositorySummary::head),
            Some(after.head()),
            "the read shows the branch the write actually landed on"
        );
        assert!(!clear, "a read that adopts the record does not spend it");
        assert_ne!(
            adopted(adopt).as_ref().map(RepositorySummary::head),
            Some(before.head()),
            "the pre-write branch is never restored by an overlapping read"
        );
    }

    /// Supplemental regression: a read that started at or after the record owns
    /// its own summary and spends the record.
    #[test]
    fn a_read_that_started_at_or_after_the_write_speaks_for_itself() {
        let (_dir, _before, after) = real_summaries();
        let fresh = FreshReadback::Summary {
            version: 3,
            checkout: CheckoutKey::of(&after),
            summary: after.clone(),
        };
        let (adopt, clear) = adopt_fresh(3, Some(&fresh), &after);
        assert!(adopt.is_none(), "an equally new read is not overridden");
        assert!(clear, "the record is spent once a read is at least as new");
        let (adopt, clear) = adopt_fresh(9, Some(&fresh), &after);
        assert!(adopt.is_none(), "a newer read is not overridden");
        assert!(clear, "a newer read spends the record too");
    }

    /// Supplemental regression: the same physical checkout counts as one
    /// identity however it was opened, and another worktree of the same
    /// repository never adopts its truth.
    #[test]
    fn the_mutation_key_names_the_actual_checkout_not_the_typed_path() {
        let (checkout, before, _after) = real_summaries();
        let aliases = tempfile::TempDir::new().expect("a temporary alias directory");
        let alias_path = aliases.path().join("checkout-alias");
        std::os::unix::fs::symlink(checkout.path(), &alias_path).expect("a real checkout alias");
        let alias = proofread_git::open(&alias_path)
            .summary()
            .expect("the repository opened through its alias")
            .clone();
        assert_ne!(
            before.path(),
            alias.path(),
            "the accepted paths must differ as Paths, not merely as displayed text"
        );
        assert_eq!(
            CheckoutKey::of(&before),
            CheckoutKey::of(&alias),
            "one physical checkout has one mutation key through a real symlink"
        );

        // A different worktree of the same repository is a different identity,
        // so one checkout's write can never be applied to the other.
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
            .expect("a tree");
        let tree = repository.find_tree(empty).expect("a tree");
        let root = repository
            .commit(Some("HEAD"), &signature, &signature, "Root", &tree, &[])
            .expect("a commit");
        let other = tempfile::TempDir::new().expect("a temporary checkout");
        let linked = other.path().join("linked");
        {
            // A worktree of the same repository needs a branch of its own; the
            // main checkout keeps `main`.
            {
                let commit = repository.find_commit(root).expect("the root commit");
                repository
                    .branch("linked", &commit, false)
                    .expect("a linked branch");
            }
            let reference = repository
                .find_reference("refs/heads/linked")
                .expect("the branch");
            let mut options = git2::WorktreeAddOptions::new();
            options.reference(Some(&reference));
            repository
                .worktree("linked", &linked, Some(&options))
                .expect("a linked worktree");
        }
        let main_summary = proofread_git::open(dir.path())
            .summary()
            .expect("the main checkout")
            .clone();
        let linked_summary = proofread_git::open(&linked)
            .summary()
            .expect("the linked checkout")
            .clone();
        assert_eq!(
            main_summary.id(),
            linked_summary.id(),
            "both checkouts share one repository identity"
        );
        assert_ne!(
            CheckoutKey::of(&main_summary),
            CheckoutKey::of(&linked_summary),
            "the worktree distinguishes them"
        );
        let fresh = FreshReadback::Summary {
            version: 5,
            checkout: CheckoutKey::of(&main_summary),
            summary: main_summary.clone(),
        };
        let (adopt, clear) = adopt_fresh(1, Some(&fresh), &linked_summary);
        assert!(
            adopt.is_none(),
            "one checkout's write truth is never adopted by another worktree"
        );
        assert!(!clear, "another worktree leaves the record alone");
        let _ = root;
    }

    /// A GPUI context test, not a UI interaction: it exercises the capability
    /// owner's own boundary, which no user surface can reach directly because
    /// the workspace only asks for commits it just listed.
    #[gpui_kit::test]
    fn a_commit_that_cannot_be_requested_says_why_instead_of_waiting(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(|cx| {
            let local = cx.new(|cx| LocalGit::new(Arc::new(ComparisonTools::new()), cx));
            let unknown = ComparisonId::new("git/0000000000000000000000000000000000000000");
            let outcome = local.update(cx, |local, cx| {
                local.request_commit(&unknown, ComparisonBase::FirstParent, cx)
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
