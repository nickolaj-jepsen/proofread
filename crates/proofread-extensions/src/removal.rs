use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const NIX_STORE: &str = "/nix/store";

/// What a folder of a plugin is found to be when its removal is asked about,
/// and once more when it is carried out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginFolder {
    Own,
    /// A link to a folder elsewhere, which stays.
    Link {
        to: PathBuf,
    },
}

/// What removing a plugin deletes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    pub(crate) path: PathBuf,
    pub(crate) folder: PluginFolder,
    pub(crate) data: PathBuf,
    /// The size of its saved data, if it has any.
    pub(crate) data_size: Option<u64>,
    pub(crate) secrets: Vec<String>,
}

impl Removal {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn folder(&self) -> &PluginFolder {
        &self.folder
    }

    pub fn data_size(&self) -> Option<u64> {
        self.data_size
    }

    /// The keys of the secrets that are kept for it, also of those that it no
    /// longer declares.
    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }
}

/// Why a plugin's folder is not for Proofread to remove, or what it is.
pub(crate) fn folder_of(plugins: &Path, path: &Path) -> Result<PluginFolder, String> {
    if !is_child(plugins, path) {
        return Err("It is not a folder in the plugins folder.".to_owned());
    }
    let found = fs::symlink_metadata(path)
        .map_err(|error| format!("Its folder cannot be read: {error}."))?;
    let is_link = found.file_type().is_symlink();
    let leads_to = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    if leads_to.starts_with(NIX_STORE) {
        return Err("It is in the Nix store, so it is removed where it was installed.".to_owned());
    }
    if fs::metadata(plugins).is_ok_and(|plugins| plugins.permissions().readonly()) {
        return Err("The plugins folder cannot be changed.".to_owned());
    }
    if is_link {
        return Ok(PluginFolder::Link { to: leads_to });
    }
    if !found.is_dir() {
        return Err("It is not a folder.".to_owned());
    }
    if found.permissions().readonly() {
        return Err("Its folder is write-protected.".to_owned());
    }
    Ok(PluginFolder::Own)
}

/// By name alone: what `path` leads to does not matter to what is deleted.
fn is_child(of: &Path, path: &Path) -> bool {
    path.is_absolute()
        && path.parent() == Some(of)
        && matches!(path.components().next_back(), Some(Component::Normal(_)))
}

/// Returns what is left and why.
pub(crate) fn delete_folder(
    plugins: &Path,
    path: &Path,
    expected: &PluginFolder,
) -> Result<(), String> {
    // Looked at again: the question can have stood for a long time.
    let found = folder_of(plugins, path)?;
    if found != *expected {
        return Err("Its folder has changed since you were asked.".to_owned());
    }
    match found {
        PluginFolder::Link { .. } => fs::remove_file(path),
        // It follows no link, neither this one nor one inside.
        PluginFolder::Own => fs::remove_dir_all(path),
    }
    .map_err(|error| format!("{error}."))
}

/// How long a write that the plugin began can come after the plugin stopped:
/// the runtime finishes it in the background, and makes the folder for it.
const LATE_WRITES: [Duration; 3] = [Duration::from_millis(100); 3];

/// Deletes a plugin's data until it stays deleted. `all` is the folder that
/// holds every plugin's data.
pub(crate) fn delete_data(all: &Path, path: &Path) -> Result<(), String> {
    let mut deleted = delete_all_of(all, path);
    for wait in LATE_WRITES {
        std::thread::sleep(wait);
        deleted = delete_all_of(all, path);
    }
    deleted
}

/// Deletes what is kept for one plugin. `all` is the folder that holds that of
/// every plugin.
pub(crate) fn delete_all_of(all: &Path, path: &Path) -> Result<(), String> {
    if !is_child(all, path) {
        return Err("It is not where it is kept for plugins.".to_owned());
    }
    let deleted = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => Err(error),
        Ok(found) if found.file_type().is_symlink() => fs::remove_file(path),
        Ok(_) => fs::remove_dir_all(path),
    };
    deleted.map_err(|error| format!("{error}."))
}

/// The bytes of the files under a folder, none of them reached by a link.
/// None when there are none.
pub(crate) fn size_of(path: &Path) -> Option<u64> {
    let mut size = None;
    let mut folders = vec![path.to_owned()];
    if fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_symlink()) {
        return Some(0);
    }
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(found) = entry.metadata() else {
                continue;
            };
            if found.is_dir() {
                folders.push(entry.path());
            } else {
                *size.get_or_insert(0) += found.len();
            }
        }
    }
    size
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use tempfile::TempDir;

    struct Place {
        root: TempDir,
        plugins: PathBuf,
    }

    impl Place {
        fn new() -> Self {
            let root = TempDir::new().expect("a temporary directory");
            let plugins = root.path().join("plugins");
            fs::create_dir(&plugins).expect("the plugins folder");
            Self { root, plugins }
        }

        fn folder(&self, name: &str) -> PathBuf {
            let path = self.root.path().join(name);
            fs::create_dir_all(path.join("inner")).expect("a folder");
            fs::write(path.join("inner/main.js"), "code").expect("a file");
            path
        }

        /// Whether the folder could be removed, and what became of it.
        fn remove(&self, path: &Path) -> Result<(), String> {
            let folder = folder_of(&self.plugins, path)?;
            delete_folder(&self.plugins, path, &folder)
        }
    }

    fn protect(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set the mode");
    }

    #[test]
    fn a_folder_goes_with_all_in_it_and_links_in_it_are_not_followed() {
        let place = Place::new();
        let elsewhere = place.folder("elsewhere");
        let other = place.folder("plugins/other");
        let path = place.folder("plugins/one");
        symlink(&elsewhere, path.join("linked")).expect("a link");
        assert_eq!(place.remove(&path), Ok(()));
        assert!(!path.exists());
        assert!(elsewhere.join("inner/main.js").is_file());
        assert!(other.join("inner/main.js").is_file());
    }

    #[test]
    fn of_a_linked_folder_only_the_link_goes() {
        let place = Place::new();
        let elsewhere = place.folder("elsewhere");
        let path = place.plugins.join("one");
        symlink(&elsewhere, &path).expect("a link");
        assert!(matches!(
            folder_of(&place.plugins, &path),
            Ok(PluginFolder::Link { .. })
        ));
        assert_eq!(place.remove(&path), Ok(()));
        assert!(fs::symlink_metadata(&path).is_err());
        assert!(elsewhere.join("inner/main.js").is_file());
    }

    #[test]
    fn nothing_but_a_direct_child_of_the_plugins_folder_is_deleted() {
        let place = Place::new();
        let elsewhere = place.folder("elsewhere");
        let deep = place.folder("plugins/one").join("inner");
        for path in [
            elsewhere.clone(),
            deep.clone(),
            place.plugins.clone(),
            place.plugins.join(".."),
            place.plugins.join("../elsewhere"),
            PathBuf::from("one"),
            PathBuf::from("/"),
        ] {
            assert!(folder_of(&place.plugins, &path).is_err(), "{path:?}");
            let deleted = delete_folder(&place.plugins, &path, &PluginFolder::Own);
            assert!(deleted.is_err(), "{path:?}");
            let deleted = delete_all_of(&place.plugins, &path);
            assert!(deleted.is_err(), "{path:?}");
        }
        assert!(elsewhere.join("inner/main.js").is_file());
        assert!(deep.join("main.js").is_file());
    }

    #[test]
    fn a_folder_that_became_a_link_after_the_question_is_left() {
        let place = Place::new();
        let elsewhere = place.folder("elsewhere");
        let path = place.folder("plugins/one");
        let asked = folder_of(&place.plugins, &path).expect("a folder");
        fs::rename(&path, place.root.path().join("moved")).expect("moved");
        symlink(&elsewhere, &path).expect("a link");
        assert!(delete_folder(&place.plugins, &path, &asked).is_err());
        assert!(path.join("inner/main.js").is_file());
    }

    #[test]
    fn a_write_protected_folder_says_why_and_stays() {
        let place = Place::new();
        let path = place.folder("plugins/one");
        protect(&path, 0o555);
        let refused = folder_of(&place.plugins, &path);
        protect(&path, 0o755);
        assert!(refused.is_err_and(|why| why.contains("write-protected")));
        protect(&place.plugins, 0o555);
        let refused = folder_of(&place.plugins, &path);
        protect(&place.plugins, 0o755);
        assert!(refused.is_err_and(|why| why.contains("plugins folder")));
        assert!(path.join("inner/main.js").is_file());
    }

    #[test]
    fn data_that_a_late_write_brings_back_is_deleted_again() {
        let place = Place::new();
        let data = place.folder("plugins/data");
        let late = data.clone();
        let writer = std::thread::spawn(move || {
            while late.exists() {
                std::thread::yield_now();
            }
            fs::create_dir_all(&late).expect("the folder again");
            fs::write(late.join("store.json"), "{}").expect("a late write");
        });
        assert_eq!(delete_data(&place.plugins, &data), Ok(()));
        writer.join().expect("the late write");
        assert!(!data.exists());
    }

    #[test]
    fn saved_data_is_measured_and_goes_without_following_a_link() {
        let place = Place::new();
        let elsewhere = place.folder("elsewhere");
        let data = place.folder("plugins/data");
        assert_eq!(size_of(&data), Some(4));
        symlink(&elsewhere, data.join("linked")).expect("a link");
        assert_eq!(delete_data(&place.plugins, &data), Ok(()));
        assert!(!data.exists());
        assert!(elsewhere.join("inner/main.js").is_file());
        assert_eq!(size_of(&data), None);
        assert_eq!(delete_data(&place.plugins, &data), Ok(()), "nothing to do");
    }
}
