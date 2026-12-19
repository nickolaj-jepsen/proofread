//! Secrets that are kept for a plugin whose folder was deleted by hand, so that
//! no page of a plugin shows them.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::authority::MANIFEST;
use crate::secrets::SecretFiles;

/// The names alone: what is kept is never read for this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrphanedSecrets {
    pub plugin: String,
    pub keys: Vec<String>,
}

/// Where to look, and the plugins that are known some other way. It reads
/// folders, so it is for the background.
#[derive(Clone)]
pub struct OrphanLook {
    pub(crate) directories: Vec<PathBuf>,
    pub(crate) files: SecretFiles,
    pub(crate) known: BTreeSet<String>,
}

impl OrphanLook {
    /// None while it cannot be told which plugins there are: one that cannot be
    /// read is not gone.
    pub fn find(&self) -> Vec<OrphanedSecrets> {
        let mut there = self.known.clone();
        for directory in &self.directories {
            let Ok(ids) = ids_in(directory) else {
                return Vec::new();
            };
            there.extend(ids);
        }
        let kept = self.files.plugins().unwrap_or_default().into_iter();
        kept.filter(|plugin| !there.contains(plugin))
            .filter_map(|plugin| {
                let keys = self.files.keys_of(&plugin).ok()?;
                (!keys.is_empty()).then_some(OrphanedSecrets { plugin, keys })
            })
            .collect()
    }

    /// Deletes those that were shown, if the plugin is still gone.
    pub fn delete(&self, shown: &OrphanedSecrets) -> Result<(), String> {
        let found = self.find().into_iter();
        let Some(now) = found.into_iter().find(|it| it.plugin == shown.plugin) else {
            return Err("They are not those of a plugin that is gone any more.".to_owned());
        };
        let asked = shown.keys.iter().filter(|key| now.keys.contains(key));
        let failed: Vec<String> = asked
            .filter_map(|key| {
                let place = (shown.plugin.clone(), key.clone());
                let error = self.files.delete(&place).err()?;
                Some(format!("{key} could not be deleted: {error}."))
            })
            .collect();
        self.files.forget_empty(&shown.plugin);
        if failed.is_empty() {
            Ok(())
        } else {
            Err(failed.join(" "))
        }
    }
}

/// The ids of all plugins in a directory, or an error when one of them cannot
/// be known.
fn ids_in(directory: &Path) -> io::Result<BTreeSet<String>> {
    if let Some(id) = id_of(directory)? {
        return Ok([id].into());
    }
    let inside = match fs::read_dir(directory) {
        // A link to a place that is not there now is another matter.
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(directory).is_err() =>
        {
            return Ok(BTreeSet::new());
        }
        inside => inside?,
    };
    let mut ids = BTreeSet::new();
    for entry in inside {
        let path = entry?.path();
        // Follows a link, and fails when it leads nowhere.
        if fs::metadata(&path)?.is_dir() {
            ids.extend(id_of(&path)?);
        }
    }
    Ok(ids)
}

fn id_of(folder: &Path) -> io::Result<Option<String>> {
    let manifest = folder.join(MANIFEST);
    let source = match fs::read_to_string(&manifest) {
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && fs::symlink_metadata(&manifest).is_err() =>
        {
            return Ok(None);
        }
        source => source?,
    };
    let fields: Value = serde_json::from_str(&source)?;
    let id = fields.get("id").and_then(Value::as_str);
    id.map(|id| Some(id.to_owned()))
        .ok_or_else(|| io::Error::other("it names no plugin"))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use tempfile::TempDir;

    struct Place {
        root: TempDir,
        look: OrphanLook,
    }

    impl Place {
        fn new() -> Self {
            let root = TempDir::new().expect("a temporary directory");
            let plugins = root.path().join("plugins");
            fs::create_dir(&plugins).expect("the plugins folder");
            let look = OrphanLook {
                directories: vec![plugins],
                files: SecretFiles::in_data_home(root.path()),
                known: ["managed".to_owned()].into(),
            };
            let place = Self { root, look };
            for plugin in ["gone", "here", "managed"] {
                place.keep(plugin, "api_key");
            }
            place.install("here", r#"{"id": "here"}"#);
            place
        }

        fn kept(&self, plugin: &str) -> PathBuf {
            self.root.path().join("plugin-secrets").join(plugin)
        }

        fn keep(&self, plugin: &str, key: &str) {
            fs::create_dir_all(self.kept(plugin)).expect("its folder");
            fs::write(self.kept(plugin).join(key), "secret").expect("a secret");
        }

        fn install(&self, folder: &str, manifest: &str) -> PathBuf {
            let folder = self.root.path().join("plugins").join(folder);
            fs::create_dir_all(&folder).expect("a plugin's folder");
            fs::write(folder.join(MANIFEST), manifest).expect("its manifest");
            folder
        }
    }

    fn gone(keys: &[&str]) -> Vec<OrphanedSecrets> {
        vec![OrphanedSecrets {
            plugin: "gone".to_owned(),
            keys: keys.iter().map(|&key| key.to_owned()).collect(),
        }]
    }

    #[test]
    fn those_of_a_plugin_whose_folder_is_gone_are_found_and_deleted() {
        let place = Place::new();
        place.keep("gone", "token");
        fs::create_dir(place.root.path().join("plugins/notes")).expect("no plugin");
        fs::write(place.root.path().join("plugins/README"), "").expect("no plugin");
        let found = place.look.find();
        assert_eq!(found, gone(&["api_key", "token"]));
        place.keep("gone", "later");
        assert_eq!(place.look.delete(&found[0]), Ok(()));
        assert_eq!(place.look.find(), gone(&["later"]), "it was not shown");
        assert_eq!(place.look.delete(&gone(&["later"])[0]), Ok(()));
        assert!(!place.kept("gone").exists());
        assert!(place.kept("here").join("api_key").exists());
        assert!(place.kept("managed").join("api_key").exists());
    }

    #[test]
    fn a_plugin_that_cannot_be_read_is_not_gone() {
        for manifest in ["{", "[]", r#"{"name": "Gone"}"#] {
            let place = Place::new();
            place.install("broken", manifest);
            assert_eq!(place.look.find(), [], "{manifest}");
        }
        let place = Place::new();
        let nowhere = place.root.path().join("nowhere");
        symlink(&nowhere, place.root.path().join("plugins/linked")).expect("a link");
        assert_eq!(place.look.find(), []);

        let place = Place::new();
        let plugins = place.root.path().join("plugins");
        let found = place.look.find();
        fs::set_permissions(&plugins, PermissionsExt::from_mode(0o000)).expect("closed");
        let closed = (place.look.find(), place.look.delete(&found[0]));
        fs::set_permissions(&plugins, PermissionsExt::from_mode(0o755)).expect("open");
        assert_eq!(closed.0, []);
        assert!(closed.1.is_err());
        assert!(place.kept("gone").join("api_key").exists());
    }

    #[test]
    fn a_plugin_that_came_back_keeps_its_secrets() {
        let place = Place::new();
        let found = place.look.find();
        place.install("again", r#"{"id": "gone"}"#);
        assert_eq!(place.look.find(), []);
        assert!(place.look.delete(&found[0]).is_err());
        assert!(place.kept("gone").join("api_key").exists());
    }

    #[test]
    fn a_link_is_neither_shown_nor_followed() {
        let place = Place::new();
        let found = place.look.find();
        let elsewhere = place.root.path().join("elsewhere");
        fs::rename(place.kept("gone"), &elsewhere).expect("moved");
        symlink(&elsewhere, place.kept("gone")).expect("a link");
        assert_eq!(place.look.find(), []);
        assert!(place.look.delete(&found[0]).is_err());
        assert!(elsewhere.join("api_key").exists());
    }

    #[test]
    fn what_cannot_be_deleted_is_named() {
        let place = Place::new();
        let found = place.look.find();
        let folder = place.kept("gone");
        fs::set_permissions(&folder, PermissionsExt::from_mode(0o555)).expect("closed");
        let deleted = place.look.delete(&found[0]);
        fs::set_permissions(&folder, PermissionsExt::from_mode(0o755)).expect("open");
        assert!(deleted.is_err_and(|why| why.contains("api_key could not be deleted")));
        assert_eq!(place.look.find(), found);
    }
}
