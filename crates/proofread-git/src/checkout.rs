use std::path::{Path, PathBuf};

use crate::HeadState;
use crate::RepositoryId;
use crate::navigation::{self, MainCheckout};
use crate::open::{head_state, open_repository};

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

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn repository(&self) -> &RepositoryId {
        &self.repository
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    pub fn branch_name(&self) -> &str {
        self.branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&self.branch)
    }

    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn head(&self) -> &HeadState {
        &self.head
    }

    pub fn head_oid(&self) -> Option<&str> {
        self.head_oid.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckoutOutcome {
    CheckedOut {
        head: HeadState,
    },
    Occupied {
        path: PathBuf,
        name: String,
        head: HeadState,
    },
    Refused {
        reason: String,
    },
    Failed {
        reason: String,
        head: Option<HeadState>,
    },
}

impl CheckoutOutcome {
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

enum Owner {
    Here,
    Elsewhere {
        path: PathBuf,
        name: String,
        head: HeadState,
    },
    Unknown {
        name: String,
        problem: String,
    },
}

/// Ownership is decided here, before the first write, for every recorded
/// checkout including the main one. That is necessary rather than redundant:
/// libgit2's own check only runs while the current `HEAD` is symbolic, and it
/// skips checkout records it cannot open, while an ownership that cannot be
/// read must be a refusal here.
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
                let Ok(name) = std::str::from_utf8(name) else {
                    return Owner::Unknown {
                        name: escaped(name),
                        problem: "its administrative name is not valid UTF-8".to_owned(),
                    };
                };
                match repository.find_worktree(name) {
                    Ok(worktree) => candidates.push(worktree.path().to_path_buf()),
                    Err(error) => {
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

fn main_head(repository: &git2::Repository) -> Option<HeadState> {
    head_state(&open_repository(repository.commondir()).ok()?).ok()
}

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

fn heads_at(head: &HeadState, branch: &str) -> bool {
    let named = match head {
        HeadState::Branch { name } => Some(name.as_str()),
        HeadState::Unborn { branch: Some(name) } => Some(name.as_str()),
        _ => None,
    };
    named.is_some_and(|name| branch == format!("refs/heads/{name}"))
}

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

fn perform(repository: &git2::Repository, request: &CheckoutRequest) -> CheckoutOutcome {
    // The tree is taken from the *captured* commit id, not from the branch
    // reference read again: between the last validation and this line the
    // reference can move, and checking out whatever it names now would write a
    // commit the caller never saw.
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
    // Submodules are left alone by a checkout, so their own state is not
    // this post-condition's question.
    if let Some(problem) = switch_aftermath(repository) {
        return partial(repository, problem);
    }
    CheckoutOutcome::CheckedOut { head }
}

fn partial(repository: &git2::Repository, reason: String) -> CheckoutOutcome {
    let head = head_state(repository).ok();
    CheckoutOutcome::Failed {
        reason: format!(
            "{reason}. The repository was read back and left as it is; nothing was rolled back."
        ),
        head,
    }
}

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

fn same_path(left: Option<&Path>, right: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    left.is_some_and(|left| canonical(left) == canonical(right))
}
