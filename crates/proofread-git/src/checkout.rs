//! The one repository mutation Proofread performs: checking out an existing
//! local branch of an existing checkout.
//!
//! This is deliberately the narrowest write in the adapter. It can only move a
//! checkout onto a branch that already exists locally at the commit the caller
//! was shown: nothing here creates a branch, creates a worktree, fetches, turns
//! a cached remote-tracking ref into a tracking branch, force-checks-out,
//! stashes, resets, deletes, or rolls anything back.
//!
//! # Order of decisions
//!
//! 1. Reopen the checkout and confirm the captured identity — shared repository,
//!    checkout directory, `HEAD` name and commit, and the target branch's full
//!    name and commit — still describes what is on disk.
//! 2. Ask whether another existing checkout already owns the branch. That
//!    answer is navigation, not mutation, and it comes *before* the working-tree
//!    gate: a dirty current checkout must not turn "open the checkout that owns
//!    this branch" into a refusal.
//! 3. Only then refuse staged, unstaged, non-ignored untracked, conflicted, or
//!    in-progress state. Unrelated ignored output does not make a checkout
//!    dirty; an ignored path the target tree would overwrite still refuses,
//!    because the native checkout plans every action before it writes and is
//!    told not to overwrite ignored files.
//!
//! # What "safe" means here
//!
//! The checkout strategy is [`git2::build::CheckoutBuilder::safe`] with
//! `overwrite_ignored(false)`; untracked and ignored files are never removed.
//! libgit2 computes the whole action list, including conflicts, before it
//! changes anything, so a conflict refusal leaves the working tree, the index,
//! and `HEAD` untouched. Execution itself is not one atomic filesystem
//! operation: a mid-way I/O failure is reported with the state actually read
//! back afterwards, never with an optimistic success and never with a
//! destructive rollback.
//!
//! `HEAD` is published after the tree is checked out, through
//! [`git2::Repository::set_head`], which is also where libgit2 refuses to
//! reassign a branch another worktree has checked out.
//!
//! # Why this publication path
//!
//! Publication is chosen for its supported semantics, not because the
//! alternatives are unusable. `set_head` is libgit2's own answer to "move this
//! checkout onto that branch": it writes the `HEAD` symbolic reference with the
//! canonical `checkout: moving from … to …` reflog message, and it performs the
//! branch-occupancy check libgit2 applies when `HEAD` is symbolic. Taking a
//! `HEAD` transaction instead (`lock_ref` → `set_symbolic_target` → `commit`)
//! is a legitimate alternative with its own ordering; using it *and* calling
//! `set_head` would be wrong, but that combination is a mistake in one design,
//! not a reason to reject transactions as a family.
//!
//! What the chosen path buys is the semantics a reviewer can observe: a real
//! reflog entry, libgit2's own occupancy refusal, and one small, well-defined
//! step whose failure is reportable. What it costs is the ability to fail
//! *before* the working tree moves when something prevents the publication
//! itself: neither the SAFE checkout's own action planning nor `set_head`'s
//! write looks for a `HEAD` lock another process holds, so the tree and the
//! index are already written when publication fails. A `HEAD` transaction that
//! locked `HEAD` for itself (and published through `set_symbolic_target` rather
//! than `set_head`) would notice that lock; that is a different design with its
//! own trade-offs, and this module does not claim it is impossible. The window
//! this design leaves is detected and reported as [`CheckoutOutcome::Failed`]
//! with the state actually read back, never retried with a force or undone with
//! a reset, and no atomicity is promised across processes or against a crash.
//!
//! Ownership is therefore decided here, before the first write, for every
//! recorded checkout including the main one, read straight from the shared Git
//! directory. That is necessary rather than redundant: libgit2's own check only
//! runs while the current `HEAD` is symbolic, and it skips checkout records it
//! cannot open, while an ownership that cannot be read must be a refusal here.
//!
//! What goes on disk is the tree of the commit id the caller captured, never the
//! branch reference read again: resolving the reference after the checks would
//! let a branch that moved in between be checked out even though it was never
//! shown. The commit on disk is confirmed by full id after publication, so a
//! branch that moved mid-write is a reported failure even when the trees happen
//! to be identical and no working-tree status could reveal it.

use std::path::{Path, PathBuf};

use crate::HeadState;
use crate::RepositoryId;
use crate::navigation::{self, MainCheckout};
use crate::open::{head_state, open_repository};

/// A request to check out one existing local branch in one existing checkout.
///
/// The caller captures the context it was showing; the adapter refuses rather
/// than acting when any part of it no longer matches the repository on disk.
/// The request owns plain data only, so it can cross to a background thread
/// where its own repository handle is opened and dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutRequest {
    path: PathBuf,
    repository: RepositoryId,
    head: HeadState,
    head_oid: Option<String>,
    branch: String,
    oid: String,
}

impl CheckoutRequest {
    /// Capture a request to check out `branch` (a full `refs/heads/…` name) at
    /// `oid` in the checkout at `path`, which the caller read as `head`.
    pub fn new(
        path: impl Into<PathBuf>,
        repository: RepositoryId,
        head: HeadState,
        head_oid: Option<String>,
        branch: impl Into<String>,
        oid: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            repository,
            head,
            head_oid,
            branch: branch.into(),
            oid: oid.into(),
        }
    }

    /// The checkout directory the branch would be checked out in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The shared repository the checkout must still belong to.
    pub fn repository(&self) -> &RepositoryId {
        &self.repository
    }

    /// The full reference name of the branch.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// The branch name without its `refs/heads/` prefix, as a user reads it.
    pub fn branch_name(&self) -> &str {
        self.branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&self.branch)
    }

    /// The full commit id the branch was shown to name.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// What `HEAD` named when the request was captured.
    pub fn head(&self) -> &HeadState {
        &self.head
    }

    /// The commit `HEAD` resolved to when the request was captured.
    pub fn head_oid(&self) -> Option<&str> {
        self.head_oid.as_deref()
    }
}

/// What happened to a checkout request.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckoutOutcome {
    /// The checkout now stands on the branch, at the commit it named.
    CheckedOut {
        /// What `HEAD` names after the checkout, read back from the repository.
        head: HeadState,
    },
    /// Another existing checkout already owns the branch. This is the answer
    /// that becomes navigation: nothing was mutated in either checkout.
    Occupied {
        /// That checkout's directory, which the workspace opens.
        path: PathBuf,
        /// That checkout's own name.
        name: String,
        /// What its `HEAD` names.
        head: HeadState,
    },
    /// Nothing was changed, and why.
    Refused {
        /// The reason, in the user's terms.
        reason: String,
    },
    /// The attempt could not be completed; `head` is what `HEAD` actually
    /// names now, when it could be read.
    Failed {
        /// What failed, in the user's terms.
        reason: String,
        /// The state actually read back after the attempt.
        head: Option<HeadState>,
    },
}

impl CheckoutOutcome {
    /// The outcome as one sentence the workspace can show, when it has one.
    pub fn explanation(&self) -> Option<String> {
        match self {
            Self::CheckedOut { .. } => None,
            Self::Occupied { name, .. } => Some(format!(
                "That branch is already checked out in `{name}`, so that worktree is opened \
                 instead."
            )),
            Self::Refused { reason } | Self::Failed { reason, .. } => Some(reason.clone()),
        }
    }
}

/// Check out one existing local branch, entirely on the caller's thread.
///
/// Every failure is stated and none of them is repaired: the caller decides
/// what to display from the outcome and from a fresh read of the repository.
pub fn checkout_branch(request: CheckoutRequest) -> CheckoutOutcome {
    if !request.branch.starts_with("refs/heads/") {
        return CheckoutOutcome::Refused {
            reason: format!(
                "`{}` is not a local branch. Only existing local branches can be checked out; \
                 a cached remote-tracking ref stays review-only.",
                request.branch
            ),
        };
    }
    let repository = match open_repository(&request.path) {
        Ok(repository) => repository,
        Err(problem) => {
            return CheckoutOutcome::Refused {
                reason: format!(
                    "This checkout could not be reopened before switching branches: {}",
                    problem.message()
                ),
            };
        }
    };
    // The captured context has to describe what is on disk *now*; anything else
    // means the repository changed outside Proofread since it was read.
    if let Err(outcome) = validate(&repository, &request) {
        return outcome;
    }
    // Ownership by another existing checkout is navigation, not mutation, so it
    // is answered before this checkout's working-tree state is considered.
    if let Some(owner) = ownership(&repository, &request) {
        return owner;
    }
    if let Some(reason) = switch_refusal(&repository) {
        return CheckoutOutcome::Refused { reason };
    }
    // The gate above can take a moment on a large checkout; the facts it was
    // decided from are re-read immediately before the first write.
    if let Err(outcome) = validate(&repository, &request) {
        return outcome;
    }
    if let Some(owner) = ownership(&repository, &request) {
        return owner;
    }
    perform(&repository, &request)
}

/// The answer ownership has for this request, when it has one.
fn ownership(repository: &git2::Repository, request: &CheckoutRequest) -> Option<CheckoutOutcome> {
    match owner_worktree(repository, request) {
        Owner::Here => None,
        Owner::Elsewhere { path, name, head } => {
            Some(CheckoutOutcome::Occupied { path, name, head })
        }
        Owner::Unknown { name, problem } => Some(CheckoutOutcome::Refused {
            reason: format!(
                "`{name}` could not be read ({problem}), so whether it already has `{}` \
                 checked out cannot be confirmed. Nothing was changed.",
                request.branch_name()
            ),
        }),
    }
}

/// Confirm the captured context still matches the repository on disk.
fn validate(
    repository: &git2::Repository,
    request: &CheckoutRequest,
) -> Result<(), CheckoutOutcome> {
    if navigation::repository_id(repository) != request.repository {
        return Err(CheckoutOutcome::Refused {
            reason: "This directory now belongs to a different repository. Nothing was \
                     changed."
                .to_owned(),
        });
    }
    if !same_path(repository.workdir(), &request.path) {
        return Err(CheckoutOutcome::Refused {
            reason: "This checkout now lives somewhere else. Nothing was changed.".to_owned(),
        });
    }
    let head = match head_state(repository) {
        Ok(head) => head,
        Err(problem) => {
            return Err(CheckoutOutcome::Refused {
                reason: format!(
                    "`HEAD` could not be read, so the checkout cannot be confirmed: {}",
                    problem.message()
                ),
            });
        }
    };
    if head != request.head {
        return Err(CheckoutOutcome::Refused {
            reason: format!(
                "The checked-out branch changed outside Proofread: it now reads {}. Nothing \
                 was changed; read the repository again before switching branches.",
                describe(&head)
            ),
        });
    }
    let head_oid = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok())
        .map(|commit| commit.id().to_string());
    if head_oid != request.head_oid {
        return Err(CheckoutOutcome::Refused {
            reason: format!(
                "`HEAD` moved to another commit outside Proofread ({} rather than {}). Nothing \
                 was changed; read the repository again before switching branches.",
                short(head_oid.as_deref()),
                short(request.head_oid.as_deref())
            ),
        });
    }
    let reference = match repository.find_reference(&request.branch) {
        Ok(reference) => reference,
        Err(error) => {
            return Err(CheckoutOutcome::Refused {
                reason: format!(
                    "`{}` could not be read any more ({}). Nothing was changed.",
                    request.branch_name(),
                    error.message()
                ),
            });
        }
    };
    if matches!(reference.symbolic_target(), Ok(Some(_))) {
        return Err(CheckoutOutcome::Refused {
            reason: format!(
                "`{}` is not a branch that can be checked out directly. Nothing was changed.",
                request.branch_name()
            ),
        });
    }
    match reference.target() {
        Some(oid) if oid.to_string() == request.oid => {}
        Some(oid) => {
            return Err(CheckoutOutcome::Refused {
                reason: format!(
                    "`{}` now points at {} rather than {}. Nothing was changed; read the \
                     branch again before switching to it.",
                    request.branch_name(),
                    short(Some(&oid.to_string())),
                    short(Some(&request.oid))
                ),
            });
        }
        None => {
            return Err(CheckoutOutcome::Refused {
                reason: format!(
                    "`{}` names no commit that can be checked out. Nothing was changed.",
                    request.branch_name()
                ),
            });
        }
    }
    Ok(())
}

/// Who already has the branch checked out.
enum Owner {
    /// Nobody else, so this checkout may switch to it.
    Here,
    /// Another existing checkout owns it.
    Elsewhere {
        path: PathBuf,
        name: String,
        head: HeadState,
    },
    /// A checkout exists whose own state could not be read, so ownership cannot
    /// be ruled out.
    Unknown { name: String, problem: String },
}

/// Look for an existing checkout that already has the branch checked out.
///
/// Every recorded checkout is opened and read again here instead of trusting
/// the catalog the workspace shows: an unreadable or replaced checkout is a
/// reason to refuse, not evidence that the branch is free.
fn owner_worktree(repository: &git2::Repository, request: &CheckoutRequest) -> Owner {
    let expected = navigation::repository_id(repository);
    let mut candidates: Vec<PathBuf> = Vec::new();
    match navigation::main_checkout(repository, &expected) {
        MainCheckout::Found(path) => candidates.push(path),
        // A linked worktree whose main checkout cannot be located still shares
        // one Git directory with it, and that directory's own `HEAD` is the main
        // checkout's. If it already names the branch, the branch has an owner
        // this request cannot open — a refusal, not a free branch.
        MainCheckout::Unknown => match main_head(repository) {
            Some(head) if heads_at(&head, &request.branch) => {
                return Owner::Unknown {
                    name: "this repository's main checkout".to_owned(),
                    problem: "it cannot be identified from the Git directory".to_owned(),
                };
            }
            Some(_) => {}
            None => {
                return Owner::Unknown {
                    name: "this repository's main checkout".to_owned(),
                    problem: "its `HEAD` could not be read".to_owned(),
                };
            }
        },
        MainCheckout::NotACheckout => {}
    }
    match repository.worktrees() {
        Ok(names) => {
            // The recorded names are administrative file names, not interface
            // strings. A legal Linux file name can be invalid UTF-8, so they are
            // read as raw bytes and a name that cannot be represented is a
            // refusal: skipping it would silently turn an unreadable owner into
            // a "free" branch.
            for name in names.iter_bytes() {
                // `iter_bytes` yields the raw file names; `get_bytes` above it
                // would have returned `None` only out of bounds, and the count
                // comes from Git itself.
                let Ok(name) = std::str::from_utf8(name) else {
                    return Owner::Unknown {
                        name: escaped(name),
                        problem: "its administrative name is not valid UTF-8".to_owned(),
                    };
                };
                match repository.find_worktree(name) {
                    Ok(worktree) => candidates.push(worktree.path().to_path_buf()),
                    Err(error) => {
                        // A record that appeared in the list a moment ago but
                        // cannot be described now is external change, not proof
                        // that the branch is free.
                        return Owner::Unknown {
                            name: escaped(name.as_bytes()),
                            problem: error.message().to_owned(),
                        };
                    }
                }
            }
        }
        Err(error) => {
            return Owner::Unknown {
                name: "the recorded worktrees".to_owned(),
                problem: error.message().to_owned(),
            };
        }
    }
    for candidate in candidates {
        if same_path(Some(&candidate), &request.path) {
            continue;
        }
        let name = candidate.file_name().map_or_else(
            || escaped(candidate.as_os_str().as_encoded_bytes()),
            |name| escaped(name.as_encoded_bytes()),
        );
        let checkout = match open_repository(&candidate) {
            Ok(checkout) => checkout,
            Err(problem) => {
                // A missing or replaced checkout cannot be assumed to be free of
                // the branch.
                return Owner::Unknown {
                    name,
                    problem: problem.message().to_owned(),
                };
            }
        };
        if navigation::repository_id(&checkout) != expected {
            return Owner::Unknown {
                name,
                problem: "it now belongs to a different repository".to_owned(),
            };
        }
        match head_state(&checkout) {
            Ok(head) if heads_at(&head, &request.branch) => {
                return Owner::Elsewhere {
                    path: candidate,
                    name,
                    head,
                };
            }
            Ok(_) => {}
            Err(problem) => {
                return Owner::Unknown {
                    name,
                    problem: problem.message().to_owned(),
                };
            }
        }
    }
    Owner::Here
}

/// What the shared Git directory's own `HEAD` names: the main checkout's branch.
///
/// It is read from the Git directory itself, so it is available even when the
/// main working tree cannot be located from there.
fn main_head(repository: &git2::Repository) -> Option<HeadState> {
    head_state(&open_repository(repository.commondir()).ok()?).ok()
}

/// A byte string as readable text, with every non-printable byte escaped.
///
/// Used for Git's own file names, which are bytes on disk: it keeps an
/// unrepresentable name nameable in a message instead of replacing it with
/// something that would mislead.
fn escaped(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for byte in bytes {
        match byte {
            b' '..=b'~' => out.push(char::from(*byte)),
            _ => out.push_str(&format!("\\x{byte:02x}")),
        }
    }
    out
}

/// Whether `head` names `branch`, including a branch that has no commit yet.
fn heads_at(head: &HeadState, branch: &str) -> bool {
    let named = match head {
        HeadState::Branch { name } => Some(name.as_str()),
        HeadState::Unborn { branch: Some(name) } => Some(name.as_str()),
        _ => None,
    };
    named.is_some_and(|name| branch == format!("refs/heads/{name}"))
}

/// Why this checkout may not be switched, if it may not.
///
/// Unrelated ignored files are not a reason: they are build output, not work a
/// branch switch would carry. A path the target tree would overwrite is caught
/// by the native checkout itself, which promises not to overwrite ignored
/// files.
fn switch_refusal(repository: &git2::Repository) -> Option<String> {
    if let Some(unfinished) = unfinished(repository) {
        return Some(format!(
            "This checkout is in the middle of {unfinished}; finish or abort it before \
             switching branches. Nothing was changed."
        ));
    }
    match local_work(repository, true) {
        Ok(None) => None,
        Ok(Some(work)) => Some(format!(
            "This checkout has {work}, so switching branches would carry local work across \
             branches. Nothing was changed; commit, stash, or discard it yourself first."
        )),
        Err(problem) => Some(format!(
            "The working tree's state could not be read ({problem}), so switching branches was \
             not attempted. Nothing was changed."
        )),
    }
}

/// What a completed switch left behind, when it left something unexpected.
///
/// It describes the state that was read back instead of claiming success, and
/// describes it without the refusal wording: by this point the checkout has
/// already happened.
fn switch_aftermath(repository: &git2::Repository) -> Option<String> {
    if let Some(unfinished) = unfinished(repository) {
        return Some(format!(
            "the branch was checked out but this checkout is in the middle of {unfinished}"
        ));
    }
    match local_work(repository, false) {
        Ok(None) => None,
        Ok(Some(work)) => Some(format!(
            "the branch was checked out but this checkout still has {work}"
        )),
        Err(problem) => Some(format!(
            "the branch was checked out but this checkout's state could not be read back ({problem})"
        )),
    }
}

/// An operation the repository is in the middle of, if it is in one.
fn unfinished(repository: &git2::Repository) -> Option<&'static str> {
    let state = repository.state();
    if state != git2::RepositoryState::Clean {
        return Some(state_name(state));
    }
    repository
        .index()
        .is_ok_and(|index| index.has_conflicts())
        .then_some("unresolved merge conflicts")
}

/// The local work a switch would carry across branches, if there is any.
///
/// `Ok(None)` is a clean checkout. `Ok(Some(…))` names what is in the way.
/// `Err(…)` says the state could not be read at all — which is never treated as
/// clean.
fn local_work(
    repository: &git2::Repository,
    include_submodules: bool,
) -> Result<Option<String>, String> {
    let mut options = git2::StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        // Ignored files are not the user's work to carry across branches, and
        // reading them is not this gate's question.
        .include_ignored(false)
        .include_unmodified(false)
        .exclude_submodules(!include_submodules)
        // A status read explains a refusal; it never writes the index.
        .no_refresh(true)
        .update_index(false);
    let statuses = repository
        .statuses(Some(&mut options))
        .map_err(|error| error.message().to_owned())?;
    let mut staged: Vec<String> = Vec::new();
    let mut unstaged: Vec<String> = Vec::new();
    let mut untracked: Vec<String> = Vec::new();
    let mut conflicted: Vec<String> = Vec::new();
    for entry in statuses.iter() {
        let path = entry.path().unwrap_or("<unreadable path>").to_owned();
        let status = entry.status();
        if status.is_conflicted() {
            conflicted.push(path.clone());
        }
        if status.intersects(
            git2::Status::INDEX_NEW
                | git2::Status::INDEX_MODIFIED
                | git2::Status::INDEX_DELETED
                | git2::Status::INDEX_RENAMED
                | git2::Status::INDEX_TYPECHANGE,
        ) {
            staged.push(path.clone());
        }
        if status.intersects(
            git2::Status::WT_MODIFIED
                | git2::Status::WT_DELETED
                | git2::Status::WT_RENAMED
                | git2::Status::WT_TYPECHANGE,
        ) {
            unstaged.push(path.clone());
        }
        if status.contains(git2::Status::WT_NEW) {
            untracked.push(path);
        }
    }
    if conflicted.is_empty() && staged.is_empty() && unstaged.is_empty() && untracked.is_empty() {
        return Ok(None);
    }
    // The first blocked file names the reason; a count keeps the sentence
    // honest when several changes are in the way.
    let mut reasons: Vec<String> = Vec::new();
    if !conflicted.is_empty() {
        reasons.push(named("unresolved conflicts", &conflicted));
    }
    if !staged.is_empty() {
        reasons.push(named("staged changes", &staged));
    }
    if !unstaged.is_empty() {
        reasons.push(named("unstaged changes", &unstaged));
    }
    if !untracked.is_empty() {
        reasons.push(named("untracked files", &untracked));
    }
    Ok(Some(reasons.join("; ")))
}

/// `staged changes (2, first `src/view.rs`)`.
fn named(kind: &str, paths: &[String]) -> String {
    let first = paths
        .first()
        .map_or_else(String::new, |path| format!("first `{path}`"));
    match paths.len() {
        1 => format!("{kind} ({first})"),
        count => format!("{kind} ({count}, {first})"),
    }
}

fn state_name(state: git2::RepositoryState) -> &'static str {
    match state {
        git2::RepositoryState::Merge => "a merge",
        git2::RepositoryState::Revert | git2::RepositoryState::RevertSequence => "a revert",
        git2::RepositoryState::CherryPick | git2::RepositoryState::CherryPickSequence => {
            "a cherry-pick"
        }
        git2::RepositoryState::Bisect => "a bisect",
        git2::RepositoryState::Rebase
        | git2::RepositoryState::RebaseInteractive
        | git2::RepositoryState::RebaseMerge => "a rebase",
        git2::RepositoryState::ApplyMailbox | git2::RepositoryState::ApplyMailboxOrRebase => {
            "an `am` session"
        }
        _ => "an unfinished operation",
    }
}

/// Check the target tree out, then publish `HEAD` on the branch.
fn perform(repository: &git2::Repository, request: &CheckoutRequest) -> CheckoutOutcome {
    // The tree is taken from the *captured* commit id, not from the branch
    // reference read again: between the last validation and this line the
    // reference can move, and checking out whatever it names now would write a
    // commit the caller never saw. The captured id is what was validated, so it
    // is the only authority for what goes on disk.
    let captured = match git2::Oid::from_str(&request.oid) {
        Ok(oid) => oid,
        Err(error) => {
            return CheckoutOutcome::Refused {
                reason: format!(
                    "`{}`'s commit id could not be read ({}). Nothing was changed.",
                    request.branch_name(),
                    error.message()
                ),
            };
        }
    };
    let tree = match repository
        .find_commit(captured)
        .and_then(|commit| commit.tree())
    {
        Ok(tree) => tree,
        Err(error) => {
            return CheckoutOutcome::Refused {
                reason: format!(
                    "The commit `{}` that `{}` was shown at could not be read ({}). Nothing was \
                     changed.",
                    short(Some(&request.oid)),
                    request.branch_name(),
                    error.message()
                ),
            };
        }
    };
    let mut collisions: Vec<PathBuf> = Vec::new();
    let checked_out = {
        let mut builder = git2::build::CheckoutBuilder::new();
        builder
            .safe()
            // The index follows the checked-out tree, so `HEAD`, the index, and
            // the working files agree afterwards instead of reporting the old
            // branch's content as a staged change.
            .update_index(true)
            .refresh(true)
            // Existing local content is never overwritten, including a file the
            // repository ignores.
            .overwrite_ignored(false)
            .allow_conflicts(false)
            .remove_untracked(false)
            .remove_ignored(false)
            .notify_on(
                git2::CheckoutNotificationType::CONFLICT | git2::CheckoutNotificationType::DIRTY,
            )
            .notify(|_, path, _, _, _| {
                if let Some(path) = path {
                    collisions.push(path.to_path_buf());
                }
                // Never cancel from here: cancellation would look like a user
                // abort, while the native conflict refusal is what preserves
                // the working tree.
                true
            });
        repository.checkout_tree(tree.as_object(), Some(&mut builder))
    };
    if let Err(error) = checked_out {
        return match error.code() {
            git2::ErrorCode::Conflict => {
                let reason = match collisions.first() {
                    Some(path) => format!(
                        "Checking out `{}` would overwrite local content at `{}`. Nothing was \
                         changed.",
                        request.branch_name(),
                        path.display()
                    ),
                    None => format!(
                        "Checking out `{}` would overwrite local content. Nothing was changed.",
                        request.branch_name()
                    ),
                };
                CheckoutOutcome::Refused { reason }
            }
            _ => partial(
                repository,
                format!(
                    "The working tree could not be switched to `{}`: {}",
                    request.branch_name(),
                    error.message()
                ),
            ),
        };
    }
    // The tree is on disk; publication is a separate step. `set_head` is used
    // without holding a `HEAD` transaction lock, and it is the call that also
    // refuses a branch another worktree has taken in the meantime.
    if let Err(error) = repository.set_head(&request.branch) {
        return partial(
            repository,
            format!(
                "The working tree was switched to `{}`, but `HEAD` could not be published on \
                 the branch: {}",
                request.branch_name(),
                error.message()
            ),
        );
    }
    let head = match head_state(repository) {
        Ok(head) => head,
        Err(problem) => {
            return partial(
                repository,
                format!(
                    "`HEAD` could not be read back after switching branches: {}",
                    problem.message()
                ),
            );
        }
    };
    if !heads_at(&head, &request.branch) {
        return partial(
            repository,
            format!(
                "`HEAD` reads {} after the switch, not `{}`",
                describe(&head),
                request.branch_name()
            ),
        );
    }
    // Success is a statement about a commit, not about a branch name: the branch
    // can move while the working tree is being written, and the tree on disk is
    // the captured commit's, so a different `HEAD` commit is a failure to state
    // rather than a success to claim.
    let actual = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok())
        .map(|commit| commit.id().to_string());
    if actual.as_deref() != Some(request.oid.as_str()) {
        return partial(
            repository,
            format!(
                "`{}` now names commit {} rather than the {} the working tree was checked out \
                 at, so `HEAD` and the checkout do not agree",
                request.branch_name(),
                short(actual.as_deref()),
                short(Some(&request.oid))
            ),
        );
    }
    // The switch itself is confirmed: `HEAD`, the index, and the tracked files
    // agree. Submodules are left alone by a checkout, so their own state is not
    // this post-condition's question.
    if let Some(problem) = switch_aftermath(repository) {
        return partial(repository, problem);
    }
    CheckoutOutcome::CheckedOut { head }
}

/// A failure after the first write: state what actually happened.
fn partial(repository: &git2::Repository, reason: String) -> CheckoutOutcome {
    let head = head_state(repository).ok();
    CheckoutOutcome::Failed {
        reason: format!(
            "{reason}. The repository was read back and left as it is; nothing was rolled back."
        ),
        head,
    }
}

/// A readable form of what `HEAD` names, for a message.
fn describe(head: &HeadState) -> String {
    match head {
        HeadState::Branch { name } => format!("branch `{name}`"),
        HeadState::Detached { short_oid } => format!("a detached `{short_oid}`"),
        HeadState::Unborn { branch: Some(name) } => format!("an unborn `{name}`"),
        HeadState::Unborn { branch: None } => "an unborn `HEAD`".to_owned(),
    }
}

fn short(oid: Option<&str>) -> String {
    oid.map_or_else(
        || "nothing".to_owned(),
        |oid| oid.chars().take(7).collect::<String>(),
    )
}

/// Whether two paths name the same directory.
fn same_path(left: Option<&Path>, right: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    left.is_some_and(|left| canonical(left) == canonical(right))
}
