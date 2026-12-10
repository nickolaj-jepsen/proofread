//! The repositories near a folder that is not one itself, to offer instead.
//!
//! [`crate::open`] opens exactly the folder it is given. When that folder is
//! not a repository, the reviewer most likely meant one beside it: the
//! repository the folder lies inside, or one of the repositories it holds.
//! These are found here and offered, never opened.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::open::open_repository;

/// How many entries of a folder are looked at for repositories, so a folder
/// with a very large number of entries costs a bounded read.
pub const NEARBY_ENTRY_LIMIT: usize = 2_000;

/// A repository offered in place of a folder that is not one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NearbyRepository {
    name: String,
    #[serde(with = "crate::wire_path")]
    path: PathBuf,
}

impl NearbyRepository {
    /// The repository's folder name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The folder to open: the checkout, or the repository itself when bare.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The repositories near a folder that is not a repository.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum Nearby {
    /// The folder lies inside this repository.
    Inside(NearbyRepository),
    /// The folder holds these repositories directly, by name.
    Holds(Vec<NearbyRepository>),
}

/// The repositories to offer for `path`, a folder that did not open as one.
///
/// A path that is not a folder has none. The repository the folder lies
/// inside comes first; failing that, the
/// repositories directly in it, one level down, ordered by name. Hidden
/// entries are skipped, and at most [`NEARBY_ENTRY_LIMIT`] entries are read.
/// As with [`crate::open`], no environment override is consulted.
pub fn nearby(path: impl AsRef<Path>) -> Option<Nearby> {
    let path = path.as_ref();
    // A path that names no folder (a typing slip) has no neighbours to offer.
    if !path.is_dir() {
        return None;
    }
    if let Some(enclosing) = enclosing(path) {
        return Some(Nearby::Inside(enclosing));
    }
    let held = held(path);
    (!held.is_empty()).then_some(Nearby::Holds(held))
}

/// The repository `path` lies inside, other than `path` itself.
fn enclosing(path: &Path) -> Option<NearbyRepository> {
    let start = path.parent()?;
    // Searching upwards is what `open` refuses to do; here it only names what
    // it finds, and the reviewer chooses whether to open it.
    let repository = git2::Repository::open_ext(
        start,
        git2::RepositoryOpenFlags::empty(),
        std::iter::empty::<&OsStr>(),
    )
    .ok()?;
    // Git names a checkout with a trailing separator; the components drop it.
    let folder: PathBuf = repository
        .workdir()
        .unwrap_or_else(|| repository.path())
        .components()
        .collect();
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let (inner, outer) = (real(path), real(&folder));
    (inner != outer && inner.starts_with(&outer)).then(|| repository_at(folder))
}

/// The repositories directly in `path`, by name.
fn held(path: &Path) -> Vec<NearbyRepository> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut held: Vec<NearbyRepository> = entries
        .take(NEARBY_ENTRY_LIMIT)
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|candidate| candidate.is_dir() && open_repository(candidate).is_ok())
        .map(repository_at)
        .collect();
    held.sort_by_cached_key(|repository| (repository.name.to_lowercase(), repository.path.clone()));
    held
}

fn repository_at(path: PathBuf) -> NearbyRepository {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    NearbyRepository { name, path }
}
