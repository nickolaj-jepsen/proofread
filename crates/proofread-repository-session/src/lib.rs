use std::path::{Path, PathBuf};

pub const MAX_KNOWN_REPOSITORIES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownRepository {
    repository: String,
    path: PathBuf,
    name: String,
    host: Option<String>,
}

impl KnownRepository {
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

    #[must_use]
    pub fn on_host(mut self, alias: impl Into<String>) -> Self {
        self.host = Some(alias.into());
        self
    }

    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// It is the shared repository *and* the checkout's actual working directory as
/// Git reports it — never the string the user typed. The same physical checkout
/// can be opened as `.`, as a relative path, or as an absolute one, and a write's
/// truth has to reach it under every accepted spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutKey<R> {
    repository: R,
    worktree: PathBuf,
}

impl<R> CheckoutKey<R> {
    pub fn new(repository: R, workdir: Option<&Path>, opened_from: &Path) -> Self {
        Self {
            repository,
            worktree: workdir.unwrap_or(opened_from).to_path_buf(),
        }
    }

    pub fn repository(&self) -> &R {
        &self.repository
    }
}

/// A checkout changes the branch a worktree stands on, and a read can be in
/// flight across that change: it captured the checkout before the write and
/// arrived after it. The fresh summary is kept with the version it belongs to,
/// so a later landing read adopts it instead of restoring the old branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreshReadback<R, S> {
    Summary {
        version: u64,
        checkout: CheckoutKey<R>,
        summary: S,
    },
    Unavailable {
        version: u64,
        checkout: CheckoutKey<R>,
        path: PathBuf,
        problem: String,
    },
}

impl<R, S> FreshReadback<R, S> {
    pub fn version(&self) -> u64 {
        match self {
            Self::Summary { version, .. } | Self::Unavailable { version, .. } => *version,
        }
    }

    pub fn checkout(&self) -> &CheckoutKey<R> {
        match self {
            Self::Summary { checkout, .. } | Self::Unavailable { checkout, .. } => checkout,
        }
    }
}

pub enum Reopened<R, S> {
    Readable {
        checkout: CheckoutKey<R>,
        path: PathBuf,
        summary: S,
    },
    Unusable {
        path: PathBuf,
        problem: String,
    },
}

/// Only when the reviewer has asked for nothing newer: a pending worktree,
/// repository, or scope request is theirs, and a write that superseded the read
/// generation would drop it for ever.
pub fn write_may_supersede(write_intent: u64, current_intent: u64) -> bool {
    write_intent == current_intent
}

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

#[derive(Clone, Debug)]
pub struct RunningCheckout<R> {
    repository: R,
    checkout: CheckoutKey<R>,
    /// The browsing context can be replaced while the write runs, so the write
    /// remembers the checkout it started in instead of reading whatever is open
    /// when it finishes.
    path: PathBuf,
    branch: String,
    /// An outcome may describe or re-read the context it came from, but it may
    /// never replace a context the user chose after asking for it.
    intent: u64,
}

impl<R> RunningCheckout<R> {
    pub fn repository(&self) -> &R {
        &self.repository
    }

    pub fn checkout(&self) -> &CheckoutKey<R> {
        &self.checkout
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckoutOperation(u64);

#[derive(Debug)]
struct PendingSettlement {
    operation: CheckoutOperation,
    branch: String,
    /// Only this read-only handoff may be superseded by user navigation.
    handoff_generation: Option<u64>,
}

#[derive(Debug)]
struct CheckoutNotice<R> {
    repository: R,
    path: PathBuf,
    message: String,
}

pub struct CheckoutChoice {
    pub display: String,
    pub local_branch: bool,
    pub checked_out_here: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Allowed,
    Deferred,
    DeferredWithNotice,
}

#[derive(Debug)]
pub enum WriteFinished<R> {
    Stale,
    HandOff(HandOff<R>),
    Answered { settled: bool },
    ReadBack(RunningCheckout<R>),
}

#[derive(Debug)]
pub struct HandOff<R> {
    written: RunningCheckout<R>,
    operation: Option<CheckoutOperation>,
    owner: PathBuf,
    name: String,
    explanation: Option<String>,
}

impl<R> HandOff<R> {
    pub fn owner(&self) -> &Path {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandedOff {
    Opening,
    Answered { settled: bool },
}

#[derive(Debug)]
pub struct RepositorySession<R, S> {
    /// Incremented whenever the repository context is replaced; results from an
    /// older generation are dropped.
    generation: u64,
    /// Incremented whenever the user asks for a different context.
    intent: u64,
    /// How many times a write has published a fresh summary.
    mutation: u64,
    fresh: Option<FreshReadback<R, S>>,
    /// It is not cleared by a new browsing request: an operation that already
    /// started writing keeps its owner until it finishes.
    checkout: Option<RunningCheckout<R>>,
    pending_settlement: Option<PendingSettlement>,
    next_checkout_operation: u64,
    checkout_notice: Option<CheckoutNotice<R>>,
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
    pub fn new() -> Self {
        Self::default()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
    }

    pub fn summary_version(&self) -> u64 {
        self.mutation
    }

    pub fn begin_request(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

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

    pub fn clear_checkout_notice(&mut self) {
        self.checkout_notice = None;
    }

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

    pub fn record_refusal(&mut self, reason: &str, shown: Option<(&R, &Path)>) {
        if let Some((repository, path)) = shown {
            self.checkout_notice = Some(CheckoutNotice {
                repository: repository.clone(),
                path: path.to_path_buf(),
                message: reason.to_owned(),
            });
        }
    }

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

    pub fn await_handoff(&mut self, generation: u64) -> bool {
        match &mut self.pending_settlement {
            Some(pending) => {
                pending.handoff_generation = Some(generation);
                true
            }
            None => false,
        }
    }

    pub fn pending_operation(&self) -> Option<CheckoutOperation> {
        self.pending_settlement
            .as_ref()
            .map(|pending| pending.operation)
    }

    pub fn handoff_for(&self, generation: u64) -> Option<CheckoutOperation> {
        self.pending_settlement
            .as_ref()
            .filter(|pending| pending.handoff_generation == Some(generation))
            .map(|pending| pending.operation)
    }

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

    pub fn checkout_in_flight(&self) -> bool {
        self.checkout.is_some()
    }

    pub fn checkout_branch(&self, shown: Option<(&R, &Path)>) -> Option<&str> {
        let running = self.checkout.as_ref()?;
        shows(shown, &running.repository, &running.path).then_some(running.branch.as_str())
    }

    pub fn checkout_notice(&self, shown: Option<(&R, &Path)>) -> Option<&str> {
        let notice = self.checkout_notice.as_ref()?;
        shows(shown, &notice.repository, &notice.path).then_some(notice.message.as_str())
    }

    pub fn close_blocked_by_owned_operation(&mut self, shown: Option<(&R, &Path)>) -> Close {
        // A checkout that has started writing cannot be abandoned by dropping
        // the browsing task or the window it was requested from, so the normal
        // close is vetoed.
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
            self.checkout_notice = notice_for(&written.repository, &written.path, explanation);
            return WriteFinished::ReadBack(written);
        };
        if same_checkout {
            if same_intent {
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
        let settled = operation.is_some_and(|operation| self.settle(operation));
        WriteFinished::Answered { settled }
    }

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

    pub fn read_back_supersedes(&self, written: &RunningCheckout<R>) -> bool {
        write_may_supersede(written.intent, self.intent)
    }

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

    pub fn adopt(&mut self, started: u64, read: &CheckoutKey<R>) -> Option<FreshReadback<R, S>> {
        let (adopt, clear) = adopt_fresh(started, self.fresh.as_ref(), read);
        if clear {
            self.fresh = None;
        }
        adopt
    }

    pub fn fresh(&self) -> Option<&FreshReadback<R, S>> {
        self.fresh.as_ref()
    }

    pub fn repositories(&self) -> &[KnownRepository] {
        &self.repositories
    }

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

    pub fn remember_repository(&mut self, entry: KnownRepository) {
        self.repositories
            .retain(|known| known.path != entry.path || known.host != entry.host);
        self.repositories.insert(0, entry);
        self.repositories.truncate(MAX_KNOWN_REPOSITORIES);
    }
}

/// It is deliberately not the browse intent:
/// inspecting another ref in the same checkout does not make that checkout's
/// own state somebody else's answer.
fn shows<R: PartialEq>(shown: Option<(&R, &Path)>, repository: &R, path: &Path) -> bool {
    shown.is_some_and(|(shown, shown_path)| shown == repository && shown_path == path)
}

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
