//! The application-owned workspace state kept between runs.
//!
//! The document and its storage live in `proofread-workspace-store`; this
//! module is the composition's side of it: it resolves the standard per-user
//! location and hands the store an explicit path.

use std::path::{Path, PathBuf};

use proofread_workspace_store::{SavedWorkspace, WorkspaceStore};

/// Where the application keeps its own state between runs.
///
/// The path is supplied by the composition: the desktop bootstrap resolves the
/// standard per-user location, and a test root supplies its own temporary one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateStore {
    store: WorkspaceStore,
}

impl StateStore {
    /// Use an explicit state file.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            store: WorkspaceStore::at(path),
        }
    }

    /// The standard per-user location for this platform: the state directory
    /// from [`proofread_extensions::current_app_directory`], then
    /// `workspace.json` inside it (`$XDG_STATE_HOME/proofread/workspace.json`
    /// on Linux).
    ///
    /// Only absolute locations are used, so the file cannot land beside
    /// whatever directory the process was started in. A host with no usable
    /// state directory gets `None`: it still runs, the window says that the
    /// reviewer's work will not be kept, and nothing is written to a
    /// temporary or working directory.
    pub fn from_environment() -> Option<Self> {
        Self::from_lookup(proofread_extensions::Platform::current(), &|name| {
            std::env::var_os(name)
        })
    }

    /// [`StateStore::from_environment`] with `lookup` in place of the process
    /// environment.
    fn from_lookup(
        platform: proofread_extensions::Platform,
        lookup: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Option<Self> {
        let directory = proofread_extensions::app_directory(
            platform,
            proofread_extensions::DirectoryKind::State,
            lookup,
        )?;
        Some(Self::at(directory.join("workspace.json")))
    }

    /// The state file this store reads and replaces.
    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub(crate) fn load(&self) -> SavedWorkspace {
        self.store.load()
    }

    pub(crate) fn save(&self, saved: &SavedWorkspace) -> std::io::Result<()> {
        self.store.save(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The resolver behind [`StateStore::from_environment`] can only produce an
    /// absolute path, whatever this host's own environment holds.
    #[test]
    fn the_environment_store_is_absolute_when_it_exists() {
        if let Some(store) = StateStore::from_environment() {
            assert!(
                store.path().is_absolute(),
                "a resolved store is never relative: {:?}",
                store.path()
            );
            assert!(
                store.path().ends_with("proofread/workspace.json"),
                "the resolved store keeps its standard file name: {:?}",
                store.path()
            );
        }
    }

    /// The store moved crates but still reads and replaces the file it always
    /// has: `$XDG_STATE_HOME/proofread/workspace.json`.
    #[test]
    fn the_state_file_stays_at_its_xdg_path() {
        let lookup = |name: &str| match name {
            "XDG_STATE_HOME" => Some("/x/state".into()),
            "HOME" => Some("/home/r".into()),
            _ => None,
        };
        let store = StateStore::from_lookup(proofread_extensions::Platform::Unix, &lookup)
            .expect("an absolute state directory");
        assert_eq!(store.path(), Path::new("/x/state/proofread/workspace.json"));
    }
}
