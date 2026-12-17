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
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
///
/// A detached `HEAD`'s abbreviated id must agree with the full id beside it
/// when the summary is read; a summary that disagrees is refused.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "RepositorySummaryFields")]
pub struct RepositorySummary {
    id: RepositoryId,
    #[serde(with = "crate::wire_path")]
    path: PathBuf,
    #[serde(with = "crate::wire_path::optional")]
    workdir: Option<PathBuf>,
    head: HeadState,
    head_oid: Option<String>,
}

/// A [`RepositorySummary`]'s fields as they are read, before they are checked.
#[derive(serde::Deserialize)]
struct RepositorySummaryFields {
    id: RepositoryId,
    #[serde(with = "crate::wire_path")]
    path: PathBuf,
    #[serde(with = "crate::wire_path::optional")]
    workdir: Option<PathBuf>,
    head: HeadState,
    head_oid: Option<String>,
}

impl TryFrom<RepositorySummaryFields> for RepositorySummary {
    type Error = String;

    fn try_from(fields: RepositorySummaryFields) -> Result<Self, Self::Error> {
        if let HeadState::Detached { short_oid } = &fields.head
            && fields.head_oid.as_deref().map(short).as_ref() != Some(short_oid)
        {
            return Err(format!(
                "the detached HEAD `{short_oid}` does not abbreviate the commit it names"
            ));
        }
        Ok(Self {
            id: fields.id,
            path: fields.path,
            workdir: fields.workdir,
            head: fields.head,
            head_oid: fields.head_oid,
        })
    }
}

impl RepositorySummary {
    pub(crate) fn new(
        id: RepositoryId,
        path: PathBuf,
        workdir: Option<PathBuf>,
        head: HeadState,
        head_oid: Option<String>,
    ) -> Self {
        Self {
            id,
            path,
            workdir,
            head,
            head_oid,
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

    /// The name of the repository itself, shared by every checkout.
    ///
    /// It is the directory holding the shared Git directory (`project` for
    /// `project/.git`), which every linked worktree reports identically. This is
    /// deliberately different from [`Self::display_name`], which names the
    /// checkout that was opened.
    pub fn repository_name(&self) -> String {
        let common = Path::new(self.id.as_str());
        let owner = if common.file_name().is_some_and(|name| name == ".git") {
            common.parent().unwrap_or(common)
        } else {
            common
        };
        owner.file_name().map_or_else(
            || owner.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// The name the workspace shows for the checkout that was opened: its
    /// directory name.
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

    /// The full commit id `HEAD` resolves to, absent while it is unborn.
    ///
    /// A branch name alone can stay the same while its commit moves outside
    /// Proofread, so a checkout that is about to change the working tree
    /// compares this full id as well as the name it was read with.
    pub fn head_oid(&self) -> Option<&str> {
        self.head_oid.as_deref()
    }
}

/// The longest identity or path a peer may report, in bytes: half of what the
/// workspace and review stores keep of a text, so the host's prefix fits.
pub const MAX_PEER_PATH_BYTES: usize = 2048;

/// The result of opening a path as a local repository.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum RepositoryOpen {
    /// A readable repository whose `HEAD` has at least one commit.
    Ready(RepositorySummary),
    /// A readable repository whose `HEAD` has no commit yet.
    Unborn(RepositorySummary),
    /// The path is not a repository Proofread can read.
    Unusable {
        /// The path the user asked to open.
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        /// Why it could not be opened, in the user's terms.
        problem: String,
    },
}

impl RepositorySummary {
    /// This summary as the repository on `host` is known here: its identity
    /// carries the host, so it never equals a local repository's. The path stays
    /// the one on that host.
    fn on_host(self, host: &str) -> Self {
        Self {
            id: self.id.on_host(host),
            ..self
        }
    }
}

impl RepositoryOpen {
    /// What a helper on `host` reported, named as this machine knows it.
    ///
    /// The client makes the identity itself and does not take the peer's word
    /// for it: the peer's Git directory is prefixed with the host, and one that
    /// is not an absolute path (one meant to look like another host, or like
    /// nothing) is not a repository.
    #[must_use]
    pub fn on_host(self, host: &str) -> Self {
        match self {
            Self::Ready(summary) | Self::Unborn(summary)
                if !summary.id.as_str().starts_with('/')
                    || summary.id.as_str().len() > MAX_PEER_PATH_BYTES
                    || summary.path.as_os_str().len() > MAX_PEER_PATH_BYTES =>
            {
                Self::Unusable {
                    path: if summary.path.as_os_str().len() > MAX_PEER_PATH_BYTES {
                        PathBuf::new()
                    } else {
                        summary.path
                    },
                    problem: format!("{host} reported a repository that has no usable identity"),
                }
            }
            Self::Ready(summary) => Self::Ready(summary.on_host(host)),
            Self::Unborn(summary) => Self::Unborn(summary.on_host(host)),
            unusable @ Self::Unusable { .. } => unusable,
        }
    }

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
/// as `GIT_DIR` are not consulted either: libgit2 reads them only when
/// `GIT_REPOSITORY_OPEN_FROM_ENV` is passed (`repository.c`: `use_env = !!(flags &
/// GIT_REPOSITORY_OPEN_FROM_ENV)`), and this adapter opens with `NO_SEARCH`
/// only.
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
            let head = match head_state(&repository) {
                Ok(head) => head,
                Err(problem) => {
                    return RepositoryOpen::Unusable {
                        path: path.to_path_buf(),
                        problem: problem.message().to_owned(),
                    };
                }
            };
            let head_oid = repository
                .head()
                .ok()
                .and_then(|head| head.peel_to_commit().ok())
                .map(|commit| commit.id().to_string());
            let summary =
                RepositorySummary::new(id, path.to_path_buf(), workdir, head.clone(), head_oid);
            match head {
                HeadState::Unborn { .. } => RepositoryOpen::Unborn(summary),
                _ => RepositoryOpen::Ready(summary),
            }
        }
    }
}

/// Open exactly the named directory, without searching enclosing directories.
pub(crate) fn open_repository(path: &Path) -> Result<git2::Repository, Problem> {
    let repository = git2::Repository::open_ext(
        path,
        git2::RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&OsStr>(),
    )
    .map_err(|error| Problem::new(problem_for(path, error)))?;
    crate::snapshot::see_snapshots(&repository);
    Ok(repository)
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

/// What `HEAD` names, decided from refs alone.
///
/// `git_repository_is_empty` compares `HEAD` with the *configured* initial
/// branch and requires that no other reference exists, so its answer depends on
/// Git configuration and therefore on the user's environment. `HEAD` itself is
/// the fact: a symbolic `HEAD` whose target does not exist is unborn, whatever
/// `init.defaultBranch` says and whatever other refs the repository has. A
/// `HEAD` that cannot be read at all is an error, never an empty history.
pub(crate) fn head_state(repository: &git2::Repository) -> Result<HeadState, crate::Problem> {
    let head = repository
        .find_reference("HEAD")
        .map_err(|error| crate::Problem::new(format!("`HEAD` could not be read: {error}")))?;
    let target = head
        .symbolic_target()
        .map_err(|error| crate::Problem::new(format!("`HEAD` could not be read: {error}")))?;
    let Some(target) = target else {
        return match head.target() {
            Some(oid) => Ok(HeadState::Detached {
                short_oid: short(&oid.to_string()),
            }),
            None => Err(crate::Problem::new(
                "`HEAD` names neither a branch nor a commit.".to_owned(),
            )),
        };
    };
    let branch = target.strip_prefix("refs/heads/").map(str::to_owned);
    match repository.find_reference(target) {
        Ok(_) => Ok(HeadState::Branch {
            name: branch.unwrap_or_else(|| target.to_owned()),
        }),
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::NotFound | git2::ErrorCode::UnbornBranch
            ) =>
        {
            Ok(HeadState::Unborn { branch })
        }
        Err(error) => Err(crate::Problem::new(format!(
            "`{target}` could not be read: {error}"
        ))),
    }
}

/// The abbreviated form of a commit id, as Git displays it.
pub(crate) fn short(oid: &str) -> String {
    oid.chars().take(7).collect()
}
