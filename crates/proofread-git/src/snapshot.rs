//! A checkout's uncommitted changes, kept so that they can be reviewed.
//!
//! A review is pinned: its findings are written on lines that must still be
//! there to be shown, updated and handed over. Files on disk change under it,
//! so a review of them is of a *snapshot*: a commit whose tree is the files as
//! they are, staged and unstaged and untracked together, and whose parent is
//! `HEAD`. Everything that reads a review of two commits then reads this one.
//!
//! # Where a snapshot is kept
//!
//! In an object store of its own, `proofread/snapshots` in the repository's
//! common Git directory, readable by its owner only. The repository's objects,
//! refs, index and files are never written: the index is changed in memory,
//! and the store borrows what the repository already has, so it holds only what
//! is new. [`crate::open`] lets every read see it. Git itself does not.
//!
//! The same files on the same `HEAD` make the same commit id, whenever they are
//! kept, so asking whether the files moved is comparing two ids.
//!
//! This is the one write besides [`crate::checkout_branch`], and it is made only
//! for a review the reviewer started. The helper on another host never calls it.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use proofread_comparison::{BranchComparisonMode, PinnedRevision};

use crate::branch::{BranchRequest, BranchTips, TipMove, new_commits_since};
use crate::open::open_repository;
use crate::problem::Problem;
use crate::uncommitted::Checkout;

/// What a snapshot of the main checkout is named. A reference name cannot hold
/// a space, so no branch is called this.
const MAIN: &str = "uncommitted changes";

/// What comes before a linked worktree's name in the name of its snapshot.
const LINKED: &str = "uncommitted changes in ";

/// The largest file a snapshot keeps a copy of.
const MAX_KEPT_BYTES: u64 = 32 * 1024 * 1024;

/// Whether a pinned revision of this name is a snapshot of uncommitted changes,
/// not a branch or a commit the repository has.
pub fn is_uncommitted_name(name: &str) -> bool {
    name == MAIN || name.starts_with(LINKED)
}

/// Keep what the checkout at `path` has not committed, as the review of it:
/// `HEAD` against every changed file as it is on disk.
pub fn snapshot_uncommitted(path: impl AsRef<Path>) -> Result<BranchRequest, Problem> {
    let repository = open_repository(path.as_ref())?;
    let Some(kept) = keep(&repository)? else {
        return Err(Problem::new("Nothing is uncommitted here any more."));
    };
    let name = if repository.is_worktree() {
        // A linked worktree's Git directory is named after it.
        let name = repository
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Problem::new("The worktree's name is not text."))?;
        format!("{LINKED}{name}")
    } else {
        MAIN.to_owned()
    };
    Ok(BranchRequest::new(
        PinnedRevision::new("HEAD", kept.head.to_string()),
        PinnedRevision::new(name, kept.commit.to_string()),
        BranchComparisonMode::TipToTip,
    ))
}

/// What became of the files a review of uncommitted changes was pinned to.
///
/// `head` is the review's snapshot and `path` any checkout of the repository.
/// Files that changed are kept, so the review can be updated to them. With
/// nothing left uncommitted, or the worktree gone, the snapshot's side is
/// [`TipMove::Gone`].
pub fn check_uncommitted(
    path: impl AsRef<Path>,
    base: &PinnedRevision,
    head: &PinnedRevision,
) -> Result<BranchTips, Problem> {
    let gone = || BranchTips::new(TipMove::Same, TipMove::Gone);
    let repository = open_repository(path.as_ref())?;
    let Some(checkout) = checkout_named(&repository, head.name()) else {
        return Ok(gone());
    };
    let repository = open_repository(&checkout)?;
    let Some(kept) = keep(&repository)? else {
        return Ok(gone());
    };
    let moved = |pinned: &PinnedRevision, now: git2::Oid, counted: bool| {
        if now.to_string() == pinned.id() {
            return TipMove::Same;
        }
        TipMove::Moved {
            to: now.to_string(),
            new_commits: git2::Oid::from_str(pinned.id())
                .ok()
                .filter(|_| counted)
                .and_then(|was| new_commits_since(&repository, was, now)),
        }
    };
    Ok(BranchTips::new(
        moved(base, kept.head, true),
        moved(head, kept.commit, false),
    ))
}

/// The files of the checkout a snapshot's name is of, while it is there.
fn checkout_named(repository: &git2::Repository, name: &str) -> Option<PathBuf> {
    let path = match name.strip_prefix(LINKED) {
        Some(linked) => repository.find_worktree(linked).ok()?.path().to_path_buf(),
        None => git2::Repository::open(repository.commondir())
            .ok()?
            .workdir()?
            .to_path_buf(),
    };
    path.is_dir().then_some(path)
}

/// A snapshot that is in the store, and the commit it stands on.
struct Kept {
    head: git2::Oid,
    commit: git2::Oid,
}

/// The last snapshot of each checkout, by what its changes were then, so that
/// looking again at files that did not change reads and writes none of them.
static LAST: Mutex<Option<HashMap<PathBuf, (String, git2::Oid)>>> = Mutex::new(None);

/// Keep the files of the checkout `repository` was opened from, or `None` when
/// they are what `HEAD` holds.
fn keep(repository: &git2::Repository) -> Result<Option<Kept>, Problem> {
    let failed = |error: git2::Error| {
        Problem::new(format!(
            "The uncommitted changes could not be kept for a review: {error}"
        ))
    };
    let checkout = Checkout::read(repository)?
        .ok_or_else(|| Problem::new("A bare repository has no files to review."))?;
    let changes = checkout.changes();
    if changes.is_empty() {
        return Ok(None);
    }
    let Some(head) = changes.head() else {
        return Err(Problem::new(
            "Make a first commit to review what comes after it: there is nothing to compare these files with yet.",
        ));
    };
    let head = git2::Oid::from_str(head).map_err(failed)?;
    let workdir = checkout.workdir().to_path_buf();
    let last = {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        last.get_or_insert_default()
            .get(&workdir)
            .filter(|(fingerprint, _)| fingerprint == changes.fingerprint())
            .map(|(_, commit)| *commit)
    };
    if let Some(commit) = last
        && repository.odb().is_ok_and(|odb| odb.exists(commit))
    {
        return Ok(Some(Kept { head, commit }));
    }

    let paths = checkout.unstaged_paths();
    for path in &paths {
        if let Ok(found) = std::fs::symlink_metadata(workdir.join(path))
            && found.is_file()
            && found.len() > MAX_KEPT_BYTES
        {
            return Err(Problem::new(format!(
                "{} is {} MB, too large to keep for a review. Ignore it or commit it first.",
                path.display(),
                found.len() / (1024 * 1024)
            )));
        }
    }

    let store = open_store(repository)?;
    repository
        .set_odb(&store.odb().map_err(failed)?)
        .map_err(failed)?;
    // Changed in memory and never written back: this `Repository` is the only
    // one that sees it.
    let mut index = repository.index().map_err(failed)?;
    let (there, deleted): (Vec<_>, Vec<_>) = paths
        .iter()
        .partition(|path| std::fs::symlink_metadata(workdir.join(path)).is_ok());
    // Deletions first: a file may have become a directory.
    for path in deleted {
        match index.remove_path(path) {
            Err(error) if error.code() != git2::ErrorCode::NotFound => return Err(failed(error)),
            _ => {}
        }
    }
    for path in there {
        if let Err(error) = index.add_path(path) {
            // Another repository inside this one, with nothing to point at.
            if workdir.join(path).is_dir() {
                continue;
            }
            return Err(Problem::new(format!(
                "{} could not be kept for a review: {error}",
                path.display()
            )));
        }
    }
    let tree = index.write_tree_to(repository).map_err(failed)?;
    let tree = repository.find_tree(tree).map_err(failed)?;
    let parent = repository.find_commit(head).map_err(failed)?;
    if parent.tree_id() == tree.id() {
        return Ok(None);
    }
    // The same author and time for every snapshot: its id is its content's.
    let author = git2::Signature::new("Proofread", "proofread@localhost", &git2::Time::new(0, 0))
        .map_err(failed)?;
    let commit = repository
        .commit(
            None,
            &author,
            &author,
            "Uncommitted changes\n",
            &tree,
            &[&parent],
        )
        .map_err(failed)?;
    LAST.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default()
        .insert(workdir, (changes.fingerprint().to_owned(), commit));
    Ok(Some(Kept { head, commit }))
}

/// Where the snapshots of `repository`, and of every worktree of it, are kept.
fn store_path(repository: &git2::Repository) -> PathBuf {
    repository.commondir().join("proofread").join("snapshots")
}

/// The store of the repository's snapshots, made when it is not there. It is a
/// bare repository that borrows the objects of the one it is in.
fn open_store(repository: &git2::Repository) -> Result<git2::Repository, Problem> {
    let path = store_path(repository);
    let failed = |error: &dyn std::fmt::Display| {
        Problem::new(format!(
            "The place for reviewed files, {}, could not be used: {error}",
            path.display()
        ))
    };
    let borrowed = path.join("objects/info/alternates");
    if !borrowed.is_file() {
        let own = repository.commondir().join("proofread");
        std::fs::create_dir_all(&own).map_err(|error| failed(&error))?;
        // A file only its owner may read is kept here too.
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| failed(&error))?;
        let mut options = git2::RepositoryInitOptions::new();
        options.bare(true).external_template(false);
        git2::Repository::init_opts(&path, &options).map_err(|error| failed(&error))?;
        std::fs::create_dir_all(path.join("objects/info")).map_err(|error| failed(&error))?;
        std::fs::write(&borrowed, "../../../objects\n").map_err(|error| failed(&error))?;
    }
    git2::Repository::open_bare(&path).map_err(|error| failed(&error))
}

/// Let `repository` read the snapshots kept beside it, when there are any.
pub(crate) fn see_snapshots(repository: &git2::Repository) {
    let objects = store_path(repository).join("objects");
    if objects.is_dir()
        && let Some(objects) = objects.to_str()
        && let Ok(odb) = repository.odb()
    {
        // Without them only a review of uncommitted changes cannot be read,
        // and it says so.
        let _ = odb.add_disk_alternate(objects);
    }
}
