use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::open::open_repository;

pub const NEARBY_ENTRY_LIMIT: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NearbyRepository {
    name: String,
    #[serde(with = "crate::wire_path")]
    path: PathBuf,
}

impl NearbyRepository {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum Nearby {
    Inside(NearbyRepository),
    Holds(Vec<NearbyRepository>),
}

pub fn nearby(path: impl AsRef<Path>) -> Option<Nearby> {
    let path = path.as_ref();
    if !path.is_dir() {
        return None;
    }
    if let Some(enclosing) = enclosing(path) {
        return Some(Nearby::Inside(enclosing));
    }
    let held = held(path);
    (!held.is_empty()).then_some(Nearby::Holds(held))
}

fn enclosing(path: &Path) -> Option<NearbyRepository> {
    let start = path.parent()?;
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
