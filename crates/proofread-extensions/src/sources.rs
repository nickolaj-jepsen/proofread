//! Where Proofread looks for plugin directories and keeps their data.
//!
//! Both locations are host decisions: a plugin cannot name where it is
//! discovered from, and it cannot name its own storage. Discovery reads the
//! directory; storage is created under it only once a plugin is approved.

use std::path::{Path, PathBuf};

/// The directories the extension host reads plugins from and writes their data
/// under.
///
/// [Proofread](crate) composes this from the environment; tests and a future
/// portable profile compose it explicitly. It is a plain pair of paths, not a
/// configuration format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSources {
    plugin_dir: PathBuf,
    data_home: PathBuf,
}

impl ExtensionSources {
    /// Use an explicit plugin directory and application data directory.
    ///
    /// `plugin_dir` holds either one plugin directory or a directory of plugin
    /// directories, each with its own `gpui-shell.json`. `data_home` is the
    /// application's own data directory; a plugin's storage is nested under it
    /// by plugin id, so an upgrade that moves the plugin directory keeps it.
    pub fn at(plugin_dir: impl Into<PathBuf>, data_home: impl Into<PathBuf>) -> Self {
        Self {
            plugin_dir: plugin_dir.into(),
            data_home: data_home.into(),
        }
    }

    /// The production locations: `${XDG_DATA_HOME:-$HOME/.local/share}/proofread`.
    ///
    /// A host with no usable home directory still starts; it uses a
    /// process-independent temporary directory rather than writing into the
    /// working directory.
    pub fn from_environment() -> Self {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| Path::new(&home).join(".local/share"))
            })
            .unwrap_or_else(|| std::env::temp_dir().join("proofread-data"))
            .join("proofread");
        Self::at(data_home.join("plugins"), data_home)
    }

    /// The directory discovery reads.
    pub fn plugin_dir(&self) -> &Path {
        &self.plugin_dir
    }

    /// The application data directory a plugin's storage is nested under.
    pub fn data_home(&self) -> &Path {
        &self.data_home
    }
}
