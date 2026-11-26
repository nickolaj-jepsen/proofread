//! Opening an existing repository and stating what its `HEAD` holds.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::RepositoryId;
use crate::problem::Problem;

/// What `HEAD` names in the opened worktree.
///
/// The checked-out branch is a fact about the checkout, not about a ref being
/// inspected, so it is reported separately from the history the workspace
/// reads.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeadState {
    /// `HEAD` is attached to this local branch.
    Branch {
        /// The branch name without its `refs/heads/` prefix.
        name: String,
    },
    /// `HEAD` points directly at a commit.
    Detached {
        /// The abbreviated commit id `HEAD` names.
        short_oid: String,
    },
    /// `HEAD` is attached to a branch that has no commit yet.
    Unborn {
        /// The branch name without its prefix, when `HEAD` names one.
        branch: Option<String>,
    },
}

/// An opened repository and the checkout it was opened from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositorySummary {
    id: RepositoryId,
    path: PathBuf,
    workdir: Option<PathBuf>,
    head: HeadState,
}

impl RepositorySummary {
    pub(crate) fn new(
        id: RepositoryId,
        path: PathBuf,
        workdir: Option<PathBuf>,
        head: HeadState,
    ) -> Self {
        Self {
            id,
            path,
            workdir,
            head,
        }
    }

    /// The shared history's identity, which outlives one checkout.
    pub fn id(&self) -> &RepositoryId {
        &self.id
    }

    /// The directory the user opened.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The name the workspace shows for this repository: its directory name.
    pub fn display_name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// The working directory of the opened checkout, absent for a bare repository.
    pub fn workdir(&self) -> Option<&Path> {
        self.workdir.as_deref()
    }

    /// What `HEAD` names in this checkout.
    pub fn head(&self) -> &HeadState {
        &self.head
    }
}

/// The result of opening a path as a local repository.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepositoryOpen {
    /// A readable repository whose `HEAD` has at least one commit.
    Ready(RepositorySummary),
    /// A readable repository whose `HEAD` has no commit yet.
    Unborn(RepositorySummary),
    /// The path is not a repository Proofread can read.
    Unusable {
        /// The path the user asked to open.
        path: PathBuf,
        /// Why it could not be opened, in the user's terms.
        problem: String,
    },
}

impl RepositoryOpen {
    /// The summary, for a repository that opened either way.
    pub fn summary(&self) -> Option<&RepositorySummary> {
        match self {
            Self::Ready(summary) | Self::Unborn(summary) => Some(summary),
            Self::Unusable { .. } => None,
        }
    }
}

/// Open an existing repository at exactly `path`.
///
/// Discovery does not walk up from the path: the user names the directory to
/// open, and a directory that is not a repository is refused with a reason
/// rather than replaced by an enclosing repository. Environment overrides such
/// as `GIT_DIR` are not consulted.
pub fn open(path: impl AsRef<Path>) -> RepositoryOpen {
    let path = path.as_ref();
    match open_repository(path) {
        Err(problem) => RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem: problem.message().to_owned(),
        },
        Ok(repository) => {
            // The shared repository, not the checkout: linked worktrees of one
            // repository report the common git directory, while `workdir` below
            // names the checkout each was opened from.
            let id = RepositoryId::new(
                repository
                    .commondir()
                    .canonicalize()
                    .unwrap_or_else(|_| repository.commondir().to_path_buf())
                    .display()
                    .to_string(),
            );
            let workdir = repository.workdir().map(Path::to_path_buf);
            let unborn = match repository.is_empty() {
                Ok(unborn) => unborn,
                Err(error) => {
                    // A `HEAD` that cannot be read is not an empty repository.
                    return RepositoryOpen::Unusable {
                        path: path.to_path_buf(),
                        problem: format!("`HEAD` could not be read: {error}"),
                    };
                }
            };
            if unborn {
                let head = HeadState::Unborn {
                    branch: unborn_branch(&repository),
                };
                return RepositoryOpen::Unborn(RepositorySummary::new(
                    id,
                    path.to_path_buf(),
                    workdir,
                    head,
                ));
            }
            let head = match repository.head() {
                Ok(head) => {
                    if repository.head_detached().unwrap_or(false) {
                        HeadState::Detached {
                            short_oid: head.target().map_or_else(
                                || "unknown".to_owned(),
                                |oid| short(oid.to_string().as_str()),
                            ),
                        }
                    } else {
                        HeadState::Branch {
                            name: head
                                .shorthand()
                                .map_or_else(|_| "unknown".to_owned(), str::to_owned),
                        }
                    }
                }
                Err(error) => {
                    return RepositoryOpen::Unusable {
                        path: path.to_path_buf(),
                        problem: format!("`HEAD` could not be read: {error}"),
                    };
                }
            };
            RepositoryOpen::Ready(RepositorySummary::new(
                id,
                path.to_path_buf(),
                workdir,
                head,
            ))
        }
    }
}

/// Open exactly the named directory, without searching enclosing directories.
pub(crate) fn open_repository(path: &Path) -> Result<git2::Repository, Problem> {
    git2::Repository::open_ext(
        path,
        git2::RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&OsStr>(),
    )
    .map_err(|error| Problem::new(problem_for(path, error)))
}

/// A readable reason a directory could not be opened as a repository.
fn problem_for(path: &Path, error: git2::Error) -> String {
    match error.code() {
        git2::ErrorCode::NotFound => format!(
            "{} does not look like a Git repository. Choose the repository or \
             worktree directory to open.",
            path.display()
        ),
        git2::ErrorCode::Auth | git2::ErrorCode::Eof => {
            format!("{} could not be read: {}", path.display(), error.message())
        }
        _ => format!(
            "{} could not be opened: {}",
            path.display(),
            error.message()
        ),
    }
}

fn unborn_branch(repository: &git2::Repository) -> Option<String> {
    let head = repository.find_reference("HEAD").ok()?;
    let target = head.symbolic_target().ok()??;
    Some(target.trim_start_matches("refs/heads/").to_owned())
}

/// The abbreviated form of a commit id, as Git displays it.
pub(crate) fn short(oid: &str) -> String {
    oid.chars().take(7).collect()
}
