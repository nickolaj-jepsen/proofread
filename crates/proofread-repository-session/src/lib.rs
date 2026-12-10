//! The repository session: which local read is still current, and the one
//! checkout command the workspace owns.
//!
//! This is the decision core behind the window's local-repository capability.
//! It is driven by explicit inputs — a request that starts, a navigation the
//! reviewer asked for, a write that finished, a read-back that landed — and
//! answers with decisions: whether a result is stale, whether a command is
//! settled, what a checkout's status line says. It spawns nothing, reads no
//! repository and holds no window; the capability that owns it does the reads
//! on its executor and turns these answers into its events.
//!
//! The session is generic over the repository identity `R` and the summary `S`
//! a read produces, so the Git adapter's own types are used unchanged by the
//! caller while this crate links no Git library.
//!
//! # Stale results
//!
//! Every read is started under a *generation*. Replacing the context the
//! workspace shows starts a new one, so a late answer for a repository, worktree
//! or ref scope the workspace no longer shows is recognised and dropped
//! ([`RepositorySession::is_current`]). Separately, every context the reviewer
//! asks for advances their *intent*: a checkout answer may describe the context
//! it came from, but it may never navigate away from one the reviewer chose
//! after asking for it.
//!
//! # One write, owned separately from browsing
//!
//! Checking out an existing local branch is the workspace's only repository
//! mutation. A checkout that has started is never abandoned by newer
//! navigation: the running write and the settlement after it (its own
//! read-back, or the read-only open of the worktree that already owns the
//! branch) are outside the read generation, and only the operation's own
//! completion clears them. One command at a time is enough, and a second
//! request while one is running is refused instead of queued.

use std::path::{Path, PathBuf};

/// How many visited repositories the in-memory picker keeps.
pub const MAX_KNOWN_REPOSITORIES: usize = 8;

/// A repository visited recently, so the picker can return to it.
///
/// The list is navigation memory, not review state: it holds the canonical
/// shared repository, its name, and the checkout to reopen. It begins empty in
/// a fresh session; the composition may seed it from the workspace state a
/// previous run committed, and every entry is opened through the ordinary
/// `open` path, so nothing about a checkout is trusted from the record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownRepository {
    repository: String,
    path: PathBuf,
    name: String,
    host: Option<String>,
}

impl KnownRepository {
    /// A repository the picker offers, by its canonical shared identity.
    pub fn new(
        repository: impl Into<String>,
        name: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repository: repository.into(),
            name: name.into(),
            path: path.into(),
            host: None,
        }
    }

    /// The same repository as it is on the host `alias`: its path is a path
    /// there, never one to open on this machine.
    #[must_use]
    pub fn on_host(mut self, alias: impl Into<String>) -> Self {
        self.host = Some(alias.into());
        self
    }

    /// The host the checkout is on, when it is not this machine.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// The canonical shared-repository identity, which outlives a checkout.
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// The checkout directory to open to return to this repository.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The name the picker shows for it: the shared repository's name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The identity of one existing checkout, as a write's metadata names it.
///
/// It is the shared repository *and* the checkout's actual working directory as
/// Git reports it — never the string the user typed. The same physical checkout
/// can be opened as `.`, as a relative path, or as an absolute one, and a write's
/// truth has to reach it under every accepted spelling. A bare repository has no
/// working directory, so the path it was opened from is the best identity there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutKey<R> {
    repository: R,
    worktree: PathBuf,
}

impl<R> CheckoutKey<R> {
    /// The identity of a checkout of `repository`, from the working directory
    /// Git reports for it, or the path it was opened from when it has none.
    pub fn new(repository: R, workdir: Option<&Path>, opened_from: &Path) -> Self {
        Self {
            repository,
            worktree: workdir.unwrap_or(opened_from).to_path_buf(),
        }
    }

    /// The shared repository the checkout belongs to.
    pub fn repository(&self) -> &R {
        &self.repository
    }
}

/// The newest post-write truth about one checkout's `HEAD`.
///
/// A checkout changes the branch a worktree stands on, and a read can be in
/// flight across that change: it captured the checkout before the write and
/// arrived after it. The fresh summary is kept with the version it belongs to,
/// so a later landing read adopts it instead of restoring the old branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreshReadback<R, S> {
    /// The checkout was read back and stands on this branch.
    Summary {
        version: u64,
        checkout: CheckoutKey<R>,
        summary: S,
    },
    /// The checkout could not be read back. The state it showed before is no
    /// longer known to be true, so it may not be presented as healthy.
    Unavailable {
        version: u64,
        checkout: CheckoutKey<R>,
        path: PathBuf,
        problem: String,
    },
}

impl<R, S> FreshReadback<R, S> {
    /// The write version this truth was recorded at.
    pub fn version(&self) -> u64 {
        match self {
            Self::Summary { version, .. } | Self::Unavailable { version, .. } => *version,
        }
    }

    /// The checkout this truth is about.
    pub fn checkout(&self) -> &CheckoutKey<R> {
        match self {
            Self::Summary { checkout, .. } | Self::Unavailable { checkout, .. } => checkout,
        }
    }
}

/// What reopening a written checkout found, before it is recorded.
pub enum Reopened<R, S> {
    /// The path opened as a checkout, identified by its own native key.
    Readable {
        checkout: CheckoutKey<R>,
        /// The path it was opened from.
        path: PathBuf,
        summary: S,
    },
    /// The path could not be opened as a repository at all.
    Unusable { path: PathBuf, problem: String },
}

/// Whether a finished write may supersede the reads that are already in flight.
///
/// Only when the reviewer has asked for nothing newer: a pending worktree,
/// repository, or scope request is theirs, and a write that superseded the read
/// generation would drop it for ever.
pub fn write_may_supersede(write_intent: u64, current_intent: u64) -> bool {
    write_intent == current_intent
}

/// What a read must show, given the newest read-back a write recorded.
///
/// `started` is the write version the read began at. A record newer than that is
/// the truth for the same checkout, so the read adopts it — a summary, or the
/// fact that the checkout cannot be read at all, which must not be replaced by an
/// older healthy looking state. A read that started at or after the record is at
/// least as new, so the record is spent (the `bool`) and the read speaks for
/// itself. A record for another checkout is never adopted.
pub fn adopt_fresh<R: Clone + PartialEq, S: Clone>(
    started: u64,
    fresh: Option<&FreshReadback<R, S>>,
    read: &CheckoutKey<R>,
) -> (Option<FreshReadback<R, S>>, bool) {
    let Some(fresh) = fresh else {
        return (None, false);
    };
    if fresh.checkout() != read {
        return (None, false);
    }
    if fresh.version() > started {
        (Some(fresh.clone()), false)
    } else {
        (None, true)
    }
}

/// The checkout that is running, for the workspace to name while it waits.
#[derive(Clone, Debug)]
pub struct RunningCheckout<R> {
    /// The shared repository the checkout belongs to.
    repository: R,
    /// The checkout's actual identity, captured from native data when the write
    /// was requested, so its read-back truth is keyed without guessing.
    checkout: CheckoutKey<R>,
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

impl<R> RunningCheckout<R> {
    /// The shared repository the checkout belongs to.
    pub fn repository(&self) -> &R {
        &self.repository
    }

    /// The written checkout's native identity.
    pub fn checkout(&self) -> &CheckoutKey<R> {
        &self.checkout
    }

    /// The checkout directory the write ran in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The branch name as the user reads it.
    pub fn branch(&self) -> &str {
        &self.branch
    }
}

/// One checkout command, from its write until its settlement is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckoutOperation(u64);

/// A checkout command whose *actual* state is still being established.
///
/// The raw write is tracked separately and is never abandoned; this records the
/// settlement that follows it — the written checkout's own read-back, or the
/// read-only open of the worktree that already owns the branch. A normal close
/// waits for it, and it is released with an event even when the checkout is not
/// the one on screen or could not be read back. At most one is outstanding: a
/// second command is refused while one is running, so the operation id
/// identifies it even if an abandoned handoff answers later.
#[derive(Debug)]
struct PendingSettlement {
    operation: CheckoutOperation,
    branch: String,
    /// Only this read-only handoff may be superseded by user navigation.
    handoff_generation: Option<u64>,
}

/// A status line about one checkout.
///
/// It is tied to the checkout it describes, so a reason from one repository or
/// worktree is never shown beside another.
#[derive(Debug)]
struct CheckoutNotice<R> {
    repository: R,
    path: PathBuf,
    message: String,
}

/// The branch a checkout was asked for, as the capability reads it natively.
pub struct CheckoutChoice {
    /// The branch name as the user reads it.
    pub display: String,
    /// Whether it is an existing local branch (`refs/heads/…`).
    pub local_branch: bool,
    /// Whether the checkout on screen already stands on it.
    pub checked_out_here: bool,
}

/// Whether a normal window close may go ahead for the owned checkout command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    /// Nothing the command owns is outstanding.
    Allowed,
    /// The command is outstanding; no checkout is on screen to say so beside.
    Deferred,
    /// The command is outstanding and its status line now says why.
    DeferredWithNotice,
}

/// What a finished write asks of the capability.
#[derive(Debug)]
pub enum WriteFinished<R> {
    /// No write was running: the answer belongs to nothing.
    Stale,
    /// Another checkout owns the branch and nobody asked for anything else, so
    /// that checkout is opened read-only; report the result to
    /// [`RepositorySession::hand_off`].
    HandOff(HandOff<R>),
    /// Another checkout owns the branch and nothing is opened. The command is
    /// answered; `settled` says whether its settlement was released.
    Answered { settled: bool },
    /// The written checkout's actual state must be read back; its status line is
    /// already recorded.
    ReadBack(RunningCheckout<R>),
}

/// The read-only open of the worktree that already owns the branch.
#[derive(Debug)]
pub struct HandOff<R> {
    written: RunningCheckout<R>,
    operation: Option<CheckoutOperation>,
    owner: PathBuf,
    name: String,
    explanation: Option<String>,
}

impl<R> HandOff<R> {
    /// The checkout that owns the branch, which is opened.
    pub fn owner(&self) -> &Path {
        &self.owner
    }

    /// That checkout's own name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// What the handoff's open did to the command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandedOff {
    /// The open is running; the command settles when it lands.
    Opening,
    /// Nothing was opened. The command is answered; `settled` says whether its
    /// settlement was released.
    Answered { settled: bool },
}

/// The decision core of one window's local-repository capability.
#[derive(Debug)]
pub struct RepositorySession<R, S> {
    /// Incremented whenever the repository context is replaced; results from an
    /// older generation are dropped.
    generation: u64,
    /// Incremented whenever the user asks for a different context.
    ///
    /// A checkout outcome is applied to the context it belongs to, which is not
    /// necessarily the context on screen when it arrives.
    intent: u64,
    /// How many times a write has published a fresh summary.
    ///
    /// A read that started before the current value can still describe the
    /// branch the checkout stood on before the write.
    mutation: u64,
    /// The newest read-back truth about the checkout a write changed.
    fresh: Option<FreshReadback<R, S>>,
    /// The checkout request that is running, if one is.
    ///
    /// It is not cleared by a new browsing request: an operation that already
    /// started writing keeps its owner until it finishes.
    checkout: Option<RunningCheckout<R>>,
    /// The owned settlement a checkout command still owes after its write.
    pending_settlement: Option<PendingSettlement>,
    next_checkout_operation: u64,
    /// What the last checkout could not do, or what it is waiting on.
    checkout_notice: Option<CheckoutNotice<R>>,
    /// Repositories visited in this session, most recent first.
    repositories: Vec<KnownRepository>,
}

impl<R, S> Default for RepositorySession<R, S> {
    fn default() -> Self {
        Self {
            generation: 0,
            intent: 0,
            mutation: 0,
            fresh: None,
            checkout: None,
            pending_settlement: None,
            next_checkout_operation: 0,
            checkout_notice: None,
            repositories: Vec::new(),
        }
    }
}

impl<R: Clone + PartialEq, S: Clone> RepositorySession<R, S> {
    /// A session with nothing open, nothing asked for and nothing written.
    pub fn new() -> Self {
        Self::default()
    }

    /// The generation the current requests belong to.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether a result started under `generation` may still be applied.
    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
    }

    /// The write version a read starting now begins at.
    pub fn summary_version(&self) -> u64 {
        self.mutation
    }

    /// Start a new generation: every read already in flight becomes stale.
    pub fn begin_request(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Record that the user asked for a different context.
    ///
    /// A status line described the checkout that was showing, so it belongs to
    /// that context and is not carried into the one the user chose. Only an
    /// already-started read-only handoff can be canceled; a raw write or
    /// required read-back keeps its owner through newer navigation. Returns
    /// whether that released the command's settlement.
    #[must_use]
    pub fn begin_navigation(&mut self) -> bool {
        self.intent = self.intent.wrapping_add(1);
        self.checkout_notice = None;
        match self
            .pending_settlement
            .as_ref()
            .filter(|pending| pending.handoff_generation.is_some())
            .map(|pending| pending.operation)
        {
            Some(operation) => self.settle(operation),
            None => false,
        }
    }

    /// Forget the status line, because a different repository is being opened.
    pub fn clear_checkout_notice(&mut self) {
        self.checkout_notice = None;
    }

    /// Why a checkout of `choice` cannot even start, if it cannot.
    ///
    /// `choice` is `None` when no repository is open.
    pub fn checkout_refusal(&self, choice: Option<&CheckoutChoice>) -> Option<String> {
        let Some(choice) = choice else {
            return Some("Open a repository before checking out a branch.".to_owned());
        };
        if let Some(running) = &self.checkout {
            let running = &running.branch;
            return Some(format!(
                "`{running}` is still being checked out. Wait for it to finish before \
                 choosing another branch."
            ));
        }
        // The command's required read-back is a single slot: a second write
        // started before the first command's actual state was recorded would
        // replace it and leave the truth about the first checkout unanswered.
        // Explicit native commands are therefore serialized until the whole
        // previous settlement is finished; ordinary navigation is not restricted.
        if let Some(pending) = &self.pending_settlement {
            let branch = &pending.branch;
            return Some(format!(
                "`{branch}` has been written and its actual state is still being read. \
                 Wait for that to finish before choosing another branch."
            ));
        }
        let name = &choice.display;
        if !choice.local_branch {
            return Some(format!(
                "`{name}` is a cached remote-tracking ref. Only existing local branches \
                 can be checked out; opening one never creates a tracking branch."
            ));
        }
        if choice.checked_out_here {
            return Some(format!("`{name}` is already the branch checked out here."));
        }
        None
    }

    /// Record why a checkout could not even be started, beside the checkout on
    /// screen (`shown`: its repository and path), if one is.
    pub fn record_refusal(&mut self, reason: &str, shown: Option<(&R, &Path)>) {
        if let Some((repository, path)) = shown {
            self.checkout_notice = Some(CheckoutNotice {
                repository: repository.clone(),
                path: path.to_path_buf(),
                message: reason.to_owned(),
            });
        }
    }

    /// Take ownership of the settlement the command about to start will need.
    pub fn begin_settlement(&mut self, branch: String) -> CheckoutOperation {
        self.next_checkout_operation = self.next_checkout_operation.wrapping_add(1);
        let operation = CheckoutOperation(self.next_checkout_operation);
        self.pending_settlement = Some(PendingSettlement {
            operation,
            branch,
            handoff_generation: None,
        });
        operation
    }

    /// Start the write of `branch` in the checkout `checkout` of `repository`,
    /// opened from `path`, owning its settlement.
    pub fn begin_checkout(
        &mut self,
        branch: String,
        repository: R,
        checkout: CheckoutKey<R>,
        path: PathBuf,
    ) -> CheckoutOperation {
        let operation = self.begin_settlement(branch.clone());
        self.checkout = Some(RunningCheckout {
            repository,
            checkout,
            path,
            branch,
            intent: self.intent,
        });
        self.checkout_notice = None;
        operation
    }

    /// Mark the command's settlement as the read-only open under `generation`,
    /// the only part of it newer navigation may cancel.
    pub fn await_handoff(&mut self, generation: u64) -> bool {
        match &mut self.pending_settlement {
            Some(pending) => {
                pending.handoff_generation = Some(generation);
                true
            }
            None => false,
        }
    }

    /// The command whose settlement is outstanding, if one is.
    pub fn pending_operation(&self) -> Option<CheckoutOperation> {
        self.pending_settlement
            .as_ref()
            .map(|pending| pending.operation)
    }

    /// The command whose read-only handoff was opened under `generation`.
    pub fn handoff_for(&self, generation: u64) -> Option<CheckoutOperation> {
        self.pending_settlement
            .as_ref()
            .filter(|pending| pending.handoff_generation == Some(generation))
            .map(|pending| pending.operation)
    }

    /// Release the owned settlement, whatever its outcome.
    ///
    /// Returns whether `operation` was the outstanding command: an old callback
    /// never releases a newer owner. A deferred normal close is waiting for this
    /// answer, not for a displayed status line, so the caller says so whenever
    /// it is released.
    #[must_use]
    pub fn settle(&mut self, operation: CheckoutOperation) -> bool {
        if self
            .pending_settlement
            .as_ref()
            .is_some_and(|pending| pending.operation == operation)
        {
            self.pending_settlement = None;
            true
        } else {
            false
        }
    }

    /// Whether a checkout write is running.
    pub fn checkout_in_flight(&self) -> bool {
        self.checkout.is_some()
    }

    /// The branch a running checkout is switching to, when it belongs to the
    /// checkout on screen.
    pub fn checkout_branch(&self, shown: Option<(&R, &Path)>) -> Option<&str> {
        let running = self.checkout.as_ref()?;
        shows(shown, &running.repository, &running.path).then_some(running.branch.as_str())
    }

    /// What the last checkout could not do, or why a close was deferred, when
    /// it is about the checkout on screen.
    pub fn checkout_notice(&self, shown: Option<(&R, &Path)>) -> Option<&str> {
        let notice = self.checkout_notice.as_ref()?;
        shows(shown, &notice.repository, &notice.path).then_some(notice.message.as_str())
    }

    /// Whether the window must stay open for the owned checkout command.
    ///
    /// The raw write and the settlement after it are one command from the
    /// reviewer's point of view, so both defer a normal close and the status
    /// line says which half is outstanding. Nothing is displayed as "writing"
    /// once the write is done.
    pub fn close_blocked_by_owned_operation(&mut self, shown: Option<(&R, &Path)>) -> Close {
        // A checkout that has started writing cannot be abandoned by dropping
        // the browsing task or the window it was requested from, so the normal
        // close is vetoed. Forced quit, a crash, or power loss are outside what
        // an in-process application can promise.
        if let Some(running) = &self.checkout {
            self.checkout_notice = Some(CheckoutNotice {
                repository: running.repository.clone(),
                path: running.path.clone(),
                message: format!(
                    "Checking out `{}` is still running. The window stays open until it finishes.",
                    running.branch
                ),
            });
            return Close::DeferredWithNotice;
        }
        let Some(pending) = &self.pending_settlement else {
            return Close::Allowed;
        };
        let Some((repository, path)) = shown else {
            return Close::Deferred;
        };
        self.checkout_notice = Some(CheckoutNotice {
            repository: repository.clone(),
            path: path.to_path_buf(),
            message: format!(
                "Finishing the checkout of `{}`: its actual state is still being read. \
                 The window stays open until it is known.",
                pending.branch
            ),
        });
        Close::DeferredWithNotice
    }

    /// Decide what a finished write leads to.
    ///
    /// `occupied` is the checkout that already owns the branch and its name,
    /// when the write found one; `explanation` is the outcome's own status line;
    /// `shown` is the checkout on screen. Two different questions are asked
    /// separately. "Is this the checkout the answer belongs to?" decides whether
    /// the workspace may be told anything at all. "Did the reviewer ask for
    /// something newer?" decides only whether this answer may *navigate* them;
    /// it never suppresses the truth about the checkout they are still looking
    /// at.
    pub fn finish_write(
        &mut self,
        occupied: Option<(PathBuf, String)>,
        explanation: Option<String>,
        shown: Option<(&R, &Path)>,
    ) -> WriteFinished<R> {
        let Some(written) = self.checkout.take() else {
            return WriteFinished::Stale;
        };
        let operation = self.pending_operation();
        let same_checkout = shows(shown, &written.repository, &written.path);
        let same_intent = self.intent == written.intent;
        let Some((owner, name)) = occupied else {
            // Success or failure, the checkout's own state is read back and
            // recorded, unconditionally. What the checkout could not do is
            // stated beside its own checkout, so it is only shown beside the
            // state it describes.
            self.checkout_notice = notice_for(&written.repository, &written.path, explanation);
            return WriteFinished::ReadBack(written);
        };
        if same_checkout {
            if same_intent {
                // Nobody has asked for anything else, so the checkout that owns
                // the branch is opened — a read-only navigation that happens
                // before any working-tree gate.
                return WriteFinished::HandOff(HandOff {
                    written,
                    operation,
                    owner,
                    name,
                    explanation,
                });
            }
            // The reviewer is reading something else in this same checkout.
            // Overriding that would be the hijack this guard exists to prevent,
            // but the explicit command must not vanish without an answer either.
            self.checkout_notice = notice_for(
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
        // Nothing is going to be opened, so this command has nothing left to
        // settle.
        let settled = operation.is_some_and(|operation| self.settle(operation));
        WriteFinished::Answered { settled }
    }

    /// Record what the handoff's open did: `opening` when the owning worktree
    /// is being opened under `generation`.
    pub fn hand_off(&mut self, handoff: HandOff<R>, opening: bool, generation: u64) -> HandedOff {
        let HandOff {
            written,
            operation,
            owner,
            explanation,
            ..
        } = handoff;
        self.checkout_notice = notice_for(&written.repository, &owner, explanation);
        if opening && self.await_handoff(generation) {
            return HandedOff::Opening;
        }
        let settled = operation.is_some_and(|operation| self.settle(operation));
        HandedOff::Answered { settled }
    }

    /// Whether the read-back of `written` may supersede the reads in flight.
    pub fn read_back_supersedes(&self, written: &RunningCheckout<R>) -> bool {
        write_may_supersede(written.intent, self.intent)
    }

    /// Record what reopening the `written` checkout found, before anything is
    /// shown, and return it stamped with its write version.
    ///
    /// Both truths are stamped the same way: a checkout that could not be read
    /// is as much a fact about this write as the branch it landed on, and an
    /// older read must not be able to present the previous, healthy looking
    /// state as current after it.
    pub fn record_read_back(
        &mut self,
        written: &CheckoutKey<R>,
        reopened: Reopened<R, S>,
    ) -> FreshReadback<R, S> {
        self.mutation = self.mutation.wrapping_add(1);
        let version = self.mutation;
        let stamped = match reopened {
            Reopened::Readable {
                checkout, summary, ..
            } if &checkout == written => FreshReadback::Summary {
                version,
                checkout,
                summary,
            },
            // The written checkout's path now belongs to something else. The old
            // owner is not paired with this repository's summary; it is known to
            // be gone, which is the conservative truth.
            Reopened::Readable { path, .. } => FreshReadback::Unavailable {
                version,
                checkout: written.clone(),
                path,
                problem: "This checkout no longer belongs to the repository that was \
                          written, so its state is unknown. Read the repository again."
                    .to_owned(),
            },
            Reopened::Unusable { path, problem } => FreshReadback::Unavailable {
                version,
                checkout: written.clone(),
                path,
                problem,
            },
        };
        self.fresh = Some(stamped.clone());
        stamped
    }

    /// Prefer the newest post-write truth over what a read of `read` captured
    /// when it started at write version `started`.
    ///
    /// A read can outlive the write it overlapped. Only the *branch fact* is
    /// replaced — the rows a read supplies are left to that read — and a read
    /// that started at or after the recorded truth spends the record and
    /// speaks for itself.
    pub fn adopt(&mut self, started: u64, read: &CheckoutKey<R>) -> Option<FreshReadback<R, S>> {
        let (adopt, clear) = adopt_fresh(started, self.fresh.as_ref(), read);
        if clear {
            self.fresh = None;
        }
        adopt
    }

    /// The newest read-back truth a write recorded, until a newer read spends it.
    pub fn fresh(&self) -> Option<&FreshReadback<R, S>> {
        self.fresh.as_ref()
    }

    /// Repositories visited recently, most recent first.
    pub fn repositories(&self) -> &[KnownRepository] {
        &self.repositories
    }

    /// Offer repositories a previous run visited, behind this session's own.
    ///
    /// Seeding is navigation memory only: it never opens anything by itself and
    /// never claims which checkout or branch is current. An entry the session
    /// already lists keeps its place.
    pub fn seed_repositories(&mut self, entries: impl IntoIterator<Item = KnownRepository>) {
        for entry in entries {
            if self
                .repositories
                .iter()
                .any(|known| known.path == entry.path && known.host == entry.host)
            {
                continue;
            }
            self.repositories.push(entry);
        }
        self.repositories.truncate(MAX_KNOWN_REPOSITORIES);
    }

    /// Record the repository a user can return to, most recent first.
    pub fn remember_repository(&mut self, entry: KnownRepository) {
        self.repositories
            .retain(|known| known.path != entry.path || known.host != entry.host);
        self.repositories.insert(0, entry);
        self.repositories.truncate(MAX_KNOWN_REPOSITORIES);
    }
}

/// Whether the workspace is showing exactly this checkout.
///
/// It is the shared repository *and* the checkout directory, which is what a
/// checkout answer belongs to. It is deliberately not the browse intent:
/// inspecting another ref in the same checkout does not make that checkout's
/// own state somebody else's answer.
fn shows<R: PartialEq>(shown: Option<(&R, &Path)>, repository: &R, path: &Path) -> bool {
    shown.is_some_and(|(shown, shown_path)| shown == repository && shown_path == path)
}

/// A status line about one checkout, when there is something to say.
fn notice_for<R: Clone>(
    repository: &R,
    path: &Path,
    message: Option<String>,
) -> Option<CheckoutNotice<R>> {
    message.map(|message| CheckoutNotice {
        repository: repository.clone(),
        path: path.to_path_buf(),
        message,
    })
}

#[cfg(test)]
mod tests;
