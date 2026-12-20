use std::path::{Path, PathBuf};

use proofread_workspace_store::{SavedWorkspace, WorkspaceStore};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateStore {
    store: WorkspaceStore,
}

impl StateStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            store: WorkspaceStore::at(path),
        }
    }

    pub fn from_environment() -> Option<Self> {
        Self::from_lookup(proofread_extensions::Platform::current(), &|name| {
            std::env::var_os(name)
        })
    }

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

    #[test]
    fn the_environment_store_is_absolute_when_it_exists() {
        if let Some(store) = StateStore::from_environment() {
            assert!(
                store.path().is_absolute(),
                "a resolved store is never relative: {:?}",
                store.path()
            );
            assert!(
                store.path().ends_with("workspace.json")
                    && store
                        .path()
                        .components()
                        .any(|part| part.as_os_str() == "proofread"),
                "the resolved store keeps its standard file name: {:?}",
                store.path()
            );
        }
    }

    #[cfg(unix)]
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
