use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::RepositoryId;
use crate::problem::Problem;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum HeadState {
    Branch { name: String },
    Detached { short_oid: String },
    Unborn { branch: Option<String> },
}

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

    pub fn id(&self) -> &RepositoryId {
        &self.id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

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

    pub fn display_name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub fn workdir(&self) -> Option<&Path> {
        self.workdir.as_deref()
    }

    pub fn head(&self) -> &HeadState {
        &self.head
    }

    pub fn head_oid(&self) -> Option<&str> {
        self.head_oid.as_deref()
    }
}

/// The longest identity or path a peer may report, in bytes: half of what the
/// workspace and review stores keep of a text, so the host's prefix fits.
pub const MAX_PEER_PATH_BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum RepositoryOpen {
    Ready(RepositorySummary),
    Unborn(RepositorySummary),
    Unusable {
        #[serde(with = "crate::wire_path")]
        path: PathBuf,
        problem: String,
    },
}

impl RepositorySummary {
    fn on_host(self, host: &str) -> Self {
        Self {
            id: self.id.on_host(host),
            ..self
        }
    }
}

impl RepositoryOpen {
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

    pub fn summary(&self) -> Option<&RepositorySummary> {
        match self {
            Self::Ready(summary) | Self::Unborn(summary) => Some(summary),
            Self::Unusable { .. } => None,
        }
    }
}

pub fn open(path: impl AsRef<Path>) -> RepositoryOpen {
    let path = path.as_ref();
    match open_repository(path) {
        Err(problem) => RepositoryOpen::Unusable {
            path: path.to_path_buf(),
            problem: problem.message().to_owned(),
        },
        Ok(repository) => {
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

/// `git_repository_is_empty` compares `HEAD` with the *configured* initial
/// branch and requires that no other reference exists, so its answer depends on
/// Git configuration and therefore on the user's environment.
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

pub(crate) fn short(oid: &str) -> String {
    oid.chars().take(7).collect()
}
