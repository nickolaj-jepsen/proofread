//! Read-only navigation: the repository's existing checkouts and its refs.
//!
//! Two questions about one repository, answered without changing anything:
//! which checkouts (worktrees) exist for it, and which local branches or
//! locally cached remote-tracking refs can be inspected. Both are reads of
//! administrative files and refs; nothing here creates a branch or worktree,
//! fetches, checks out, or touches `HEAD`, the index, or a working file.
//!
//! The adapter returns owned, plain data. Each worktree's `HEAD` is read by
//! opening that checkout in this function and dropping the handle again, so no
//! native Git type leaves the adapter, and a checkout that disappeared is
//! reported as an entry with a problem instead of silently vanishing from the
//! list.

use std::path::{Path, PathBuf};

use crate::RepositoryId;
use crate::history::read_ref_tips;
use crate::open::{head_state, open_repository};
use crate::problem::Problem;
use crate::{HeadState, RefKind, RefTip};

/// One existing checkout of the repository.
///
/// The path is the checkout's top-level directory, which is what the workspace
/// opens to review it. `head` is absent when the checkout exists in the
/// repository's records but cannot be read, in which case `problem` says why —
/// a moved or deleted linked worktree is a fact to report, not to hide.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeEntry {
    #[serde(with = "crate::wire_path")]
    path: PathBuf,
    name: String,
    head: Option<HeadState>,
    problem: Option<String>,
    is_main: bool,
}

impl WorktreeEntry {
    pub(crate) fn new(
        path: PathBuf,
        name: String,
        head: Option<HeadState>,
        problem: Option<String>,
        is_main: bool,
    ) -> Self {
        Self {
            path,
            name,
            head,
            problem,
            is_main,
        }
    }

    /// The checkout's directory, which the workspace opens.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The checkout's own name: its directory name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What `HEAD` names in this checkout, when it could be read.
    pub fn head(&self) -> Option<&HeadState> {
        self.head.as_ref()
    }

    /// Why this checkout could not be read, when it could not.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Whether this is the repository's main checkout rather than a linked one.
    pub fn is_main(&self) -> bool {
        self.is_main
    }
}

/// The most local branches whose activity is read: the most recently changed.
pub const BRANCH_ACTIVITY_LIMIT: usize = 50;

/// When a local branch last changed, and how far it has gone past the default
/// branch: what a list of branches to review is ordered and described by.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchActivity {
    tip: RefTip,
    committed_seconds: i64,
    ahead: Option<usize>,
}

impl BranchActivity {
    /// The branch, as the rest of the catalog names it.
    pub fn tip(&self) -> &RefTip {
        &self.tip
    }

    /// When its tip was committed, in seconds since the Unix epoch.
    pub fn committed_seconds(&self) -> i64 {
        self.committed_seconds
    }

    /// How many commits it has that the default branch does not, when the
    /// repository has a default branch and the two share history.
    pub fn ahead(&self) -> Option<usize> {
        self.ahead
    }
}

/// The read-only navigation catalog of one repository.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NavigationCatalog {
    worktrees: Vec<WorktreeEntry>,
    refs: Vec<RefTip>,
    tags: Vec<RefTip>,
    default_branch: Option<String>,
    branch_activity: Vec<BranchActivity>,
    problem: Option<String>,
}

impl NavigationCatalog {
    /// Every existing checkout, the main one first.
    pub fn worktrees(&self) -> &[WorktreeEntry] {
        &self.worktrees
    }

    /// Every inspectable ref: local branches, then cached remote-tracking refs.
    pub fn refs(&self) -> &[RefTip] {
        &self.refs
    }

    /// Every tag, by full name, peeled to the commit it labels. They are kept
    /// apart from [`Self::refs`]: a tag is revealed in the history, but it is
    /// not a branch to check out or review.
    pub fn tags(&self) -> &[RefTip] {
        &self.tags
    }

    /// The full name of the branch a reviewer most plausibly means by "the
    /// target": the repository's default branch.
    ///
    /// It is what a remote's `HEAD` points at, read from the refs stored on
    /// disk (no network), as the matching local branch when there is one;
    /// otherwise `main`, then `master`. `None` when none of these exists, so a
    /// caller never invents a default.
    pub fn default_branch(&self) -> Option<&str> {
        self.default_branch.as_deref()
    }

    /// The local branches other than the default branch, most recently changed
    /// first, at most [`BRANCH_ACTIVITY_LIMIT`] of them.
    pub fn branch_activity(&self) -> &[BranchActivity] {
        &self.branch_activity
    }

    /// Why part of the catalog could not be read, when it could not.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }
}

/// Read the existing worktrees and refs of the repository at `path`.
///
/// The catalog is read in one pass on the caller's (background) thread: each
/// checkout is opened only to read its `HEAD`, and refs are read from the
/// repository's own ref database. No network request is made even when
/// remote-tracking refs are present: they are reported exactly as they are
/// stored on disk.
pub fn read_navigation(path: impl AsRef<Path>) -> Result<NavigationCatalog, Problem> {
    let repository = open_repository(path.as_ref())?;
    let expected = repository_id(&repository);

    let mut worktrees: Vec<WorktreeEntry> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut problem: Option<String> = None;

    // The main checkout is the one sharing this repository's Git directory. It
    // is only offered once its own canonical Git directory has been confirmed to
    // be *this* repository's: a directory that merely sits beside the shared Git
    // directory can easily be another repository altogether.
    match main_checkout(&repository, &expected) {
        MainCheckout::Found(main_path) => {
            seen.push(canonical(&main_path));
            // The candidate was validated above, so its head is readable.
            worktrees.push(describe_checkout(main_path, true, &expected));
        }
        MainCheckout::Unknown => {
            // The Git directory holds no back-pointer to the main working tree
            // (a repository created with `--separate-git-dir` and no
            // `core.worktree` is one), so there is nothing truthful to list.
            problem = Some(
                "This repository's main checkout cannot be identified from its Git \
                 directory, so only existing worktrees are listed."
                    .to_owned(),
            );
        }
        MainCheckout::NotACheckout => {}
    }

    let names = repository
        .worktrees()
        .map_err(|error| Problem::new(format!("The worktrees could not be listed: {error}")))?;
    let mut linked: Vec<WorktreeEntry> = Vec::new();
    for index in 0..names.len() {
        let Ok(Some(name)) = names.get(index) else {
            continue;
        };
        match repository.find_worktree(name) {
            Ok(worktree) => {
                let path = worktree.path().to_path_buf();
                let key = canonical(&path);
                if seen.contains(&key) {
                    // The same checkout cannot be listed twice: the main
                    // checkout is already reported above.
                    continue;
                }
                seen.push(key);
                linked.push(describe_checkout(path, false, &expected));
            }
            Err(error) => {
                // A worktree the repository still records but cannot describe
                // is not navigable; say so instead of listing a checkout that
                // cannot be opened.
                problem.get_or_insert_with(|| {
                    format!("A linked worktree `{name}` could not be read: {error}")
                });
            }
        }
    }
    linked.sort_by(|left, right| left.name.cmp(&right.name));
    worktrees.extend(linked);

    // The repository's refs are read by the history adapter, so the workspace
    // has one enumeration of full ref names and their tips. A detached `HEAD`
    // is a tip of its own there; it is not a picker destination (the picker's
    // own "HEAD" row returns to the default history), so it is left out here.
    // Tags label commits in the history; they are not branches to check out or
    // review, so they are listed apart from `refs`.
    let all_tips = read_ref_tips(&repository)?;
    let tags: Vec<RefTip> = all_tips
        .iter()
        .filter(|tip| tip.kind() == RefKind::Tag)
        .cloned()
        .collect();
    let refs: Vec<RefTip> = all_tips
        .into_iter()
        .filter(|tip| !matches!(tip.kind(), RefKind::Head | RefKind::Tag))
        .collect();
    let default_branch = default_branch(&repository, &refs);
    let branch_activity = branch_activity(&repository, &refs, default_branch.as_deref());
    Ok(NavigationCatalog {
        worktrees,
        refs,
        tags,
        default_branch,
        branch_activity,
        problem,
    })
}

/// The local branches other than `default`, most recently committed first,
/// with how far each is ahead of `default`. A branch whose tip cannot be read
/// is left out: it is not a branch anybody could review.
fn branch_activity(
    repository: &git2::Repository,
    refs: &[RefTip],
    default: Option<&str>,
) -> Vec<BranchActivity> {
    let default_oid = default
        .and_then(|name| refs.iter().find(|tip| tip.name() == name))
        .and_then(|tip| git2::Oid::from_str(tip.oid()).ok());
    let mut activity: Vec<BranchActivity> = refs
        .iter()
        .filter(|tip| tip.kind() == RefKind::LocalBranch && Some(tip.name()) != default)
        .filter_map(|tip| {
            let oid = git2::Oid::from_str(tip.oid()).ok()?;
            let commit = repository.find_commit(oid).ok()?;
            Some(BranchActivity {
                tip: tip.clone(),
                committed_seconds: commit.time().seconds(),
                ahead: None,
            })
        })
        .collect();
    activity.sort_by(|left, right| {
        right
            .committed_seconds
            .cmp(&left.committed_seconds)
            .then_with(|| left.tip.name().cmp(right.tip.name()))
    });
    activity.truncate(BRANCH_ACTIVITY_LIMIT);
    if let Some(default_oid) = default_oid {
        for entry in &mut activity {
            let Ok(oid) = git2::Oid::from_str(entry.tip.oid()) else {
                continue;
            };
            // Unrelated histories have no "ahead" worth saying.
            if repository.merge_base(oid, default_oid).is_err() {
                continue;
            }
            entry.ahead = repository
                .graph_ahead_behind(oid, default_oid)
                .ok()
                .map(|(ahead, _)| ahead);
        }
    }
    activity
}

/// The repository's default branch among `refs`: what a remote `HEAD` names
/// (`origin` first), preferring the local branch of that name, else `main`,
/// else `master`.
fn default_branch(repository: &git2::Repository, refs: &[RefTip]) -> Option<String> {
    let listed = |name: &str| refs.iter().any(|tip| tip.name() == name);
    let mut remote_heads: Vec<(String, String)> = Vec::new();
    if let Ok(references) = repository.references_glob("refs/remotes/*/HEAD") {
        for reference in references.flatten() {
            if let (Ok(name), Ok(Some(target))) = (reference.name(), reference.symbolic_target()) {
                remote_heads.push((name.to_owned(), target.to_owned()));
            }
        }
    }
    // `origin` is the conventional remote; any other remote's head follows.
    remote_heads.sort_by_key(|(name, _)| !name.starts_with("refs/remotes/origin/"));
    for (_, target) in &remote_heads {
        // `refs/remotes/origin/develop` → the local `refs/heads/develop`.
        let local = target
            .strip_prefix("refs/remotes/")
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, branch)| format!("refs/heads/{branch}"));
        if let Some(local) = local.filter(|local| listed(local)) {
            return Some(local);
        }
        if listed(target) {
            return Some(target.clone());
        }
    }
    ["refs/heads/main", "refs/heads/master"]
        .into_iter()
        .find(|name| listed(name))
        .map(str::to_owned)
}

/// Where the repository's main checkout is, as far as the Git directory says.
pub(crate) enum MainCheckout {
    /// A directory whose canonical Git directory is this same repository.
    Found(PathBuf),
    /// The repository's own Git directory names no working tree for it.
    Unknown,
    /// The repository was opened from a bare Git directory: it has no main
    /// checkout, and inventing one would be a lie.
    NotACheckout,
}

/// Resolve the main checkout of `repository`, validating repository identity.
///
/// A linked worktree's shared Git directory has no general back-pointer to the
/// main working tree: the conventional layout puts it in the parent directory,
/// but a repository created with `--separate-git-dir` stores its Git directory
/// wherever the user asked, so that parent may be an unrelated repository. The
/// only candidates considered are (in order) the public `core.worktree`
/// configuration when it is set, and the conventional parent directory; each is
/// opened and its canonical Git directory compared with `expected`. A candidate
/// that belongs to another repository is never classified as a worktree.
pub(crate) fn main_checkout(
    repository: &git2::Repository,
    expected: &RepositoryId,
) -> MainCheckout {
    if !repository.is_worktree() {
        // The repository was opened through its own working tree, so that
        // directory is the main checkout by construction.
        return match repository.workdir() {
            Some(workdir) => MainCheckout::Found(workdir.to_path_buf()),
            None => MainCheckout::NotACheckout,
        };
    }
    // A configured working tree is the repository's own statement about where
    // its main checkout lives; it still has to pass the same identity check.
    if let Some(hinted) = configured_worktree(repository)
        && let Some(found) = opens_as(hinted, expected)
    {
        return MainCheckout::Found(found);
    }
    match repository.commondir().parent() {
        Some(parent) => match opens_as(parent.to_path_buf(), expected) {
            Some(found) => MainCheckout::Found(found),
            None => MainCheckout::Unknown,
        },
        None => MainCheckout::Unknown,
    }
}

/// `core.worktree`, resolved against the shared Git directory, when it is set.
///
/// The configuration of a repository is a read of its own files; nothing here
/// writes or repairs it.
fn configured_worktree(repository: &git2::Repository) -> Option<PathBuf> {
    let configured = repository.config().ok()?.get_path("core.worktree").ok()?;
    Some(if configured.is_absolute() {
        configured
    } else {
        repository.commondir().join(configured)
    })
}

/// The path when it opens as `expected`, so a guessed directory is never
/// accepted as a checkout of an unrelated repository.
fn opens_as(path: PathBuf, expected: &RepositoryId) -> Option<PathBuf> {
    let repository = open_repository(&path).ok()?;
    (repository_id(&repository) == *expected).then_some(path)
}

/// This repository's identity: the canonical path of its shared Git directory.
///
/// It is the same value [`crate::open`] reports, so a candidate checkout can be
/// compared with the repository the user asked about.
pub(crate) fn repository_id(repository: &git2::Repository) -> RepositoryId {
    RepositoryId::new(
        repository
            .commondir()
            .canonicalize()
            .unwrap_or_else(|_| repository.commondir().to_path_buf())
            .display()
            .to_string(),
    )
}

/// Describe one checkout by reading its own `HEAD`.
///
/// The handle is opened and dropped here. A checkout whose canonical Git
/// directory is a different repository is reported as unavailable — its head is
/// never shown as part of this repository — and a missing directory produces an
/// entry with a problem instead of quietly vanishing from the list.
fn describe_checkout(path: PathBuf, is_main: bool, expected: &RepositoryId) -> WorktreeEntry {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let repository = match open_repository(&path) {
        Ok(repository) => repository,
        Err(error) => {
            return WorktreeEntry::new(
                path,
                name,
                None,
                Some(format!(
                    "This checkout could not be opened: {}",
                    error.message()
                )),
                is_main,
            );
        }
    };
    if repository_id(&repository) != *expected {
        return WorktreeEntry::new(
            path,
            name,
            None,
            Some(
                "This checkout now belongs to a different repository, so it cannot be \
                 opened as part of this one."
                    .to_owned(),
            ),
            is_main,
        );
    }
    match head_state(&repository) {
        Ok(head) => WorktreeEntry::new(path, name, Some(head), None, is_main),
        Err(error) => {
            WorktreeEntry::new(path, name, None, Some(error.message().to_owned()), is_main)
        }
    }
}

/// A path key that identifies one checkout even when two spellings name it.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
