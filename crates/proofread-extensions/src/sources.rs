//! Where Proofread looks for plugin directories and keeps their data.
//!
//! Both locations are host decisions: a plugin cannot name where it is
//! discovered from, and it cannot name its own storage. Discovery reads the
//! directory; storage is created under it only once a plugin is approved.

use std::collections::BTreeMap;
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
    data_home: Option<PathBuf>,
    bundled_dir: Option<PathBuf>,
    forge_api_bases: BTreeMap<String, String>,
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
            data_home: Some(data_home.into()),
            bundled_dir: None,
            forge_api_bases: BTreeMap::new(),
        }
    }

    /// Send a forge provider's API requests to `base` instead of the address
    /// the provider declared.
    ///
    /// This is a host decision, like the plugin directories: the provider
    /// never names where its requests go, and the connected account's token is
    /// sent only to the origin it was connected for, the address chosen here
    /// or the one the provider declared at that moment. It lets a test, or a
    /// reviewer using a self-hosted instance, point the real provider at
    /// another endpoint; an account connected before is not sent there.
    pub fn with_forge_api_base(
        mut self,
        provider: impl Into<String>,
        base: impl Into<String>,
    ) -> Self {
        self.forge_api_bases.insert(provider.into(), base.into());
        self
    }

    /// Also discover the first-party plugins shipped with the application from
    /// `bundled_dir`.
    ///
    /// A plugin found here is bundled: it loads at startup without an approval
    /// prompt, because it shipped with the application the user already chose
    /// to trust. Where the directory is, and so which plugins count as bundled,
    /// is a decision of the application's packaging, never of a plugin and
    /// never of the user's own plugin directory. Bundled plugins shadow a
    /// manually installed plugin with the same id, so installing a copy cannot
    /// borrow a bundled plugin's trust or replace it.
    pub fn with_bundled_dir(mut self, bundled_dir: impl Into<PathBuf>) -> Self {
        self.bundled_dir = Some(bundled_dir.into());
        self
    }

    /// The production locations: the platform's per-user data directory
    /// (see [`current_app_directory`](crate::current_app_directory)).
    ///
    /// A host with no usable per-user directory still starts, with the bundled
    /// plugins only: it keeps no account and no plugin storage, and never
    /// falls back to a temporary or working directory.
    pub fn from_environment() -> Self {
        let sources =
            Self::in_data_directory(crate::current_app_directory(crate::DirectoryKind::Data));
        let sources = match bundled_dir_from_environment() {
            Some(bundled) => sources.with_bundled_dir(bundled),
            None => sources,
        };
        // A self-hosted or test GitHub API address, for the bundled provider.
        match std::env::var("PROOFREAD_GITHUB_API_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        {
            Some(base) => sources.with_forge_api_base("github", base.trim()),
            None => sources,
        }
    }

    /// The sources under `data_directory`, or without any storage when none
    /// could be determined.
    pub fn in_data_directory(data_directory: Option<PathBuf>) -> Self {
        match data_directory {
            Some(directory) => Self::at(directory.join("plugins"), directory),
            None => Self {
                plugin_dir: PathBuf::new(),
                data_home: None,
                bundled_dir: None,
                forge_api_bases: BTreeMap::new(),
            },
        }
    }

    /// The API addresses the host overrides, by provider id.
    pub fn forge_api_bases(&self) -> &BTreeMap<String, String> {
        &self.forge_api_bases
    }

    /// The directory discovery reads.
    pub fn plugin_dir(&self) -> &Path {
        &self.plugin_dir
    }

    /// The directory of first-party plugins shipped with the application, when
    /// this installation has one.
    pub fn bundled_dir(&self) -> Option<&Path> {
        self.bundled_dir.as_deref()
    }

    /// The application data directory a plugin's storage is nested under.
    ///
    /// Nothing when the host has no per-user data directory: a connected
    /// account and a plugin's storage then cannot be kept.
    pub fn data_home(&self) -> Option<&Path> {
        self.data_home.as_deref()
    }
}

/// Where the packaged application keeps its first-party plugins.
///
/// `PROOFREAD_BUNDLED_PLUGINS` names the directory explicitly (a launcher
/// wrapper sets it); otherwise `share/proofread/plugins` beside the
/// executable's `bin` directory is used when it exists. A development build has
/// neither and simply has no bundled plugins.
fn bundled_dir_from_environment() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("PROOFREAD_BUNDLED_PLUGINS").filter(|v| !v.is_empty())
    {
        return Some(PathBuf::from(explicit));
    }
    let executable = std::env::current_exe().ok()?;
    let packaged = executable
        .parent()?
        .parent()?
        .join("share/proofread/plugins");
    packaged.is_dir().then_some(packaged)
}
