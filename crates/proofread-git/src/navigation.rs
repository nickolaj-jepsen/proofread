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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeEntry {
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

/// The read-only navigation catalog of one repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationCatalog {
    worktrees: Vec<WorktreeEntry>,
    refs: Vec<RefTip>,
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
    // The main checkout is the one sharing this repository's Git directory,
    // unless the repository *is* the main checkout, in which case it is the
    // directory the user opened. A linked worktree's administrative directory
    // lives under the main repository's `.git`, whose parent is that checkout.
    let main_path = if repository.is_worktree() {
        repository.commondir().parent().map(Path::to_path_buf)
    } else {
        repository.workdir().map(Path::to_path_buf)
    };

    let mut worktrees: Vec<WorktreeEntry> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut problem: Option<String> = None;

    if let Some(main_path) = main_path {
        let key = canonical(&main_path);
        seen.push(key);
        worktrees.push(describe_checkout(main_path, true));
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
                linked.push(describe_checkout(path, false));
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
    let refs: Vec<RefTip> = read_ref_tips(&repository)?
        .into_iter()
        .filter(|tip| tip.kind() != RefKind::Head)
        .collect();
    Ok(NavigationCatalog {
        worktrees,
        refs,
        problem,
    })
}

/// Describe one checkout by reading its own `HEAD`.
///
/// The handle is opened and dropped here: a missing directory or a moved
/// checkout produces an entry with a problem, while a readable one reports the
/// branch or detached commit it actually has.
fn describe_checkout(path: PathBuf, is_main: bool) -> WorktreeEntry {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    match open_repository(&path) {
        Ok(repository) => match head_state(&repository) {
            Ok(head) => WorktreeEntry::new(path, name, Some(head), None, is_main),
            Err(error) => {
                WorktreeEntry::new(path, name, None, Some(error.message().to_owned()), is_main)
            }
        },
        Err(error) => WorktreeEntry::new(
            path,
            name,
            None,
            Some(format!(
                "This checkout could not be opened: {}",
                error.message()
            )),
            is_main,
        ),
    }
}

/// A path key that identifies one checkout even when two spellings name it.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
