use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSources {
    plugin_dir: PathBuf,
    data_home: Option<PathBuf>,
    bundled_dir: Option<PathBuf>,
    forge_api_bases: BTreeMap<String, String>,
    forge_sign_in_origins: BTreeMap<String, String>,
}

impl ExtensionSources {
    pub fn at(plugin_dir: impl Into<PathBuf>, data_home: impl Into<PathBuf>) -> Self {
        Self {
            plugin_dir: plugin_dir.into(),
            data_home: Some(data_home.into()),
            bundled_dir: None,
            forge_api_bases: BTreeMap::new(),
            forge_sign_in_origins: BTreeMap::new(),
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

    /// The declared sign-in endpoints keep their paths.
    pub fn with_forge_sign_in_origin(
        mut self,
        provider: impl Into<String>,
        origin: impl Into<String>,
    ) -> Self {
        self.forge_sign_in_origins
            .insert(provider.into(), origin.into());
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
        let setting = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let sources = match setting("PROOFREAD_GITHUB_API_URL") {
            Some(base) => sources.with_forge_api_base("github", base),
            None => sources,
        };
        match setting("PROOFREAD_GITHUB_SIGN_IN_URL") {
            Some(origin) => sources.with_forge_sign_in_origin("github", origin),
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
                forge_sign_in_origins: BTreeMap::new(),
            },
        }
    }

    pub fn forge_api_bases(&self) -> &BTreeMap<String, String> {
        &self.forge_api_bases
    }

    pub fn forge_sign_in_origins(&self) -> &BTreeMap<String, String> {
        &self.forge_sign_in_origins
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
    packaged_plugins(&executable)
        .into_iter()
        .find(|packaged| packaged.is_dir())
}

/// Where a package keeps the plugins it ships, seen from its executable:
/// `bin/proofread` beside `share/`, or `Contents/MacOS/proofread` in a macOS
/// application, whose files are in `Contents/Resources`.
fn packaged_plugins(executable: &Path) -> Vec<PathBuf> {
    let Some(above) = executable.parent().and_then(Path::parent) else {
        return Vec::new();
    };
    vec![
        above.join("share/proofread/plugins"),
        above.join("Resources/plugins"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_keeps_its_plugins_beside_the_folder_of_its_executable() {
        assert_eq!(
            packaged_plugins(Path::new("/opt/proofread/bin/proofread")),
            [
                Path::new("/opt/proofread/share/proofread/plugins"),
                Path::new("/opt/proofread/Resources/plugins"),
            ]
        );
        assert_eq!(
            packaged_plugins(Path::new(
                "/Applications/Proofread.app/Contents/MacOS/proofread"
            ))[1],
            Path::new("/Applications/Proofread.app/Contents/Resources/plugins")
        );
        assert!(packaged_plugins(Path::new("proofread")).is_empty());
    }
}
