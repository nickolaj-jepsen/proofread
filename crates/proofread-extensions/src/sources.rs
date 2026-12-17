use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSources {
    plugin_dir: PathBuf,
    data_home: Option<PathBuf>,
    bundled_dir: Option<PathBuf>,
    forge_api_bases: BTreeMap<String, String>,
}

impl ExtensionSources {
    pub fn at(plugin_dir: impl Into<PathBuf>, data_home: impl Into<PathBuf>) -> Self {
        Self {
            plugin_dir: plugin_dir.into(),
            data_home: Some(data_home.into()),
            bundled_dir: None,
            forge_api_bases: BTreeMap::new(),
        }
    }

    pub fn with_forge_api_base(
        mut self,
        provider: impl Into<String>,
        base: impl Into<String>,
    ) -> Self {
        self.forge_api_bases.insert(provider.into(), base.into());
        self
    }

    pub fn with_bundled_dir(mut self, bundled_dir: impl Into<PathBuf>) -> Self {
        self.bundled_dir = Some(bundled_dir.into());
        self
    }

    pub fn from_environment() -> Self {
        let sources =
            Self::in_data_directory(crate::current_app_directory(crate::DirectoryKind::Data));
        let sources = match bundled_dir_from_environment() {
            Some(bundled) => sources.with_bundled_dir(bundled),
            None => sources,
        };
        match std::env::var("PROOFREAD_GITHUB_API_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        {
            Some(base) => sources.with_forge_api_base("github", base.trim()),
            None => sources,
        }
    }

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

    pub fn forge_api_bases(&self) -> &BTreeMap<String, String> {
        &self.forge_api_bases
    }

    pub fn plugin_dir(&self) -> &Path {
        &self.plugin_dir
    }

    pub fn bundled_dir(&self) -> Option<&Path> {
        self.bundled_dir.as_deref()
    }

    pub fn data_home(&self) -> Option<&Path> {
        self.data_home.as_deref()
    }
}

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
