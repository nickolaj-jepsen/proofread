//! What a person enters for a plugin and nobody else is to read.
//!
//! Each is one file that only they can read, outside the preferences. Its text
//! goes to the plugin it was entered for and nowhere else: no type here that
//! holds it can be printed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use proofread_atomic_file::{read_text, replace_privately};

use crate::removal::delete_all_of;

const FOLDER: &str = "plugin-secrets";

/// Long tokens and the keys of several lines fit.
pub const MAX_SECRET: usize = 64 * 1024;

/// A plugin's id and the key of one of its settings.
pub(crate) type Place = (String, String);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Secret(String);

impl Secret {
    /// What was typed or pasted, without the space around it.
    pub(crate) fn entered(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Nothing was entered.".to_owned());
        }
        if text.len() > MAX_SECRET {
            return Err(format!(
                "It is longer than {} KB, the most that can be kept.",
                MAX_SECRET / 1024
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

/// What can be told of a secret.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretStanding {
    pub is_set: bool,
    /// It is being saved or removed.
    pub is_changing: bool,
    /// Why it could not be read, saved or removed, in a sentence.
    pub problem: Option<String>,
}

#[derive(Clone)]
pub(crate) struct SecretFiles(PathBuf);

impl SecretFiles {
    pub(crate) fn in_data_home(data_home: &Path) -> Self {
        Self(data_home.join(FOLDER))
    }

    pub(crate) fn folder(&self, plugin: &str) -> Option<PathBuf> {
        is_name(plugin).then(|| self.0.join(plugin))
    }

    fn file(&self, (plugin, key): &Place) -> io::Result<PathBuf> {
        self.folder(plugin)
            .filter(|_| is_name(key))
            .map(|folder| folder.join(key))
            .ok_or_else(|| io::Error::other("its name cannot be that of a file"))
    }

    fn read(&self, place: &Place) -> io::Result<Option<Secret>> {
        let text = read_text(&self.file(place)?, MAX_SECRET)?;
        Ok(text.and_then(|text| Secret::entered(&text).ok()))
    }

    fn save(&self, place: &Place, secret: &Secret) -> io::Result<()> {
        let file = self.file(place)?;
        create_private(&self.0)?;
        file.parent().map_or(Ok(()), create_private)?;
        replace_privately(&file, secret.text().as_bytes())
    }

    fn delete(&self, place: &Place) -> io::Result<()> {
        match fs::remove_file(self.file(place)?) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The keys of what is kept for a plugin, also those it no longer declares.
    pub(crate) fn keys_of(&self, plugin: &str) -> io::Result<Vec<String>> {
        let Some(folder) = self.folder(plugin) else {
            return Ok(Vec::new());
        };
        let inside = match fs::read_dir(folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            inside => inside?,
        };
        let names = inside.map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()));
        let mut keys: Vec<String> = names.collect::<io::Result<_>>()?;
        keys.retain(|key| is_name(key));
        keys.sort();
        Ok(keys)
    }

    pub(crate) fn delete_all_of(&self, plugin: &str) -> Result<(), String> {
        self.folder(plugin)
            .map_or(Ok(()), |folder| delete_all_of(&self.0, &folder))
    }
}

/// Whether this is the name of one file in its folder on every system.
fn is_name(name: &str) -> bool {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
    let stem = name.split('.').next().unwrap_or_default();
    let is_device = ["con", "prn", "aux", "nul"].contains(&stem)
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|last: char| last.is_ascii_digit()));
    !name.is_empty()
        && name.len() <= 200
        && name.bytes().all(is_plain)
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !is_device
}

/// A folder that only the current user can look into. One that leads elsewhere
/// is refused.
fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)?;
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Err(io::Error::other("its folder is a link to another place"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What is to be kept in place of what is, or nothing.
pub(crate) type SecretChanges = BTreeMap<Place, Option<Secret>>;

/// Carries the changes out and tells which of them failed.
pub(crate) fn save(
    files: Option<&SecretFiles>,
    changes: &SecretChanges,
) -> BTreeMap<Place, Result<(), String>> {
    let end = |place: &Place, secret: &Option<Secret>| match (files, secret) {
        (None, _) => Err("It could not be saved: there is no folder to keep it in.".to_owned()),
        (Some(files), Some(secret)) => files
            .save(place, secret)
            .map_err(|error| format!("It could not be saved: {error}.")),
        (Some(files), None) => files
            .delete(place)
            .map_err(|error| format!("It could not be removed, so it is still kept: {error}.")),
    };
    changes
        .iter()
        .map(|(place, secret)| (place.clone(), end(place, secret)))
        .collect()
}

#[derive(Default)]
pub(crate) struct SecretState {
    pub(crate) files: Option<SecretFiles>,
    /// What is on disk.
    kept: BTreeMap<Place, Secret>,
    unsaved: SecretChanges,
    saving: SecretChanges,
    problems: BTreeMap<Place, String>,
}

impl SecretState {
    pub(crate) fn in_data_home(data_home: Option<&Path>) -> Self {
        Self {
            files: data_home.map(SecretFiles::in_data_home),
            ..Self::default()
        }
    }

    fn is_changing(&self, place: &Place) -> bool {
        self.unsaved.contains_key(place) || self.saving.contains_key(place)
    }

    /// Takes up what is on disk for these, but for what is being changed.
    pub(crate) fn read(&mut self, places: BTreeSet<Place>) {
        let Some(files) = self.files.clone() else {
            return;
        };
        for place in places {
            if self.is_changing(&place) {
                continue;
            }
            match files.read(&place) {
                Ok(secret) => {
                    match secret {
                        Some(secret) => self.kept.insert(place.clone(), secret),
                        None => self.kept.remove(&place),
                    };
                    self.problems.remove(&place);
                }
                Err(error) => {
                    self.kept.remove(&place);
                    let why = match error.kind() {
                        io::ErrorKind::FileTooLarge => {
                            format!("it is larger than {} KB", MAX_SECRET / 1024)
                        }
                        // The error would name what is in it.
                        io::ErrorKind::InvalidData => "it is not text".to_owned(),
                        _ => error.to_string(),
                    };
                    let why = format!("What is kept for it cannot be read: {why}.");
                    self.problems.insert(place, why);
                }
            }
        }
    }

    pub(crate) fn standing(&self, place: &Place) -> SecretStanding {
        SecretStanding {
            is_set: self.kept.contains_key(place),
            is_changing: self.is_changing(place),
            problem: self.problems.get(place).cloned(),
        }
    }

    pub(crate) fn of(&self, plugin: &str) -> BTreeMap<String, Secret> {
        let its = self.kept.iter().filter(|((of, _), _)| of == plugin);
        its.map(|((_, key), secret)| (key.clone(), secret.clone()))
            .collect()
    }

    pub(crate) fn enter(&mut self, place: Place, text: &str) -> Result<(), String> {
        let secret = Secret::entered(text)?;
        self.change(place, Some(secret));
        Ok(())
    }

    pub(crate) fn change(&mut self, place: Place, to: Option<Secret>) {
        self.problems.remove(&place);
        self.unsaved.insert(place, to);
    }

    pub(crate) fn is_to_save(&self) -> bool {
        !self.unsaved.is_empty()
    }

    pub(crate) fn begin_to_save(&mut self) -> SecretChanges {
        self.saving = std::mem::take(&mut self.unsaved);
        self.saving.clone()
    }

    /// Tells whether what is kept is another.
    pub(crate) fn finish_saving(&mut self, ends: BTreeMap<Place, Result<(), String>>) -> bool {
        let mut saved = std::mem::take(&mut self.saving);
        let mut is_changed = false;
        for (place, end) in ends {
            match (end, saved.remove(&place).flatten()) {
                (Ok(()), Some(secret)) => {
                    self.kept.insert(place, secret);
                    is_changed = true;
                }
                (Ok(()), None) => is_changed |= self.kept.remove(&place).is_some(),
                (Err(why), _) => {
                    self.problems.insert(place, why);
                }
            }
        }
        is_changed
    }

    /// Nothing more is saved for a plugin that is being removed.
    pub(crate) fn drop_changes_of(&mut self, plugin: &str) {
        self.unsaved.retain(|(of, _), _| of != plugin);
    }

    pub(crate) fn forget(&mut self, plugin: &str) {
        self.kept.retain(|(of, _), _| of != plugin);
        self.problems.retain(|(of, _), _| of != plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "made-up key";

    fn place(key: &str) -> Place {
        ("dev.example.one".to_owned(), key.to_owned())
    }

    fn carry_out(state: &mut SecretState) -> bool {
        let changes = state.begin_to_save();
        let ends = save(state.files.as_ref(), &changes);
        state.finish_saving(ends)
    }

    fn texts(state: &SecretState) -> Vec<String> {
        let its = state.of("dev.example.one");
        its.values().map(|it| it.text().to_owned()).collect()
    }

    #[test]
    fn a_secret_counts_once_it_is_saved_and_is_read_again() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        state.enter(place("key"), "  made-up\n key \n").expect("it");
        assert!(state.standing(&place("key")).is_changing);
        assert!(texts(&state).is_empty(), "not before it is saved");
        assert!(carry_out(&mut state));
        assert_eq!(texts(&state), ["made-up\n key"]);

        let mut later = SecretState::in_data_home(Some(home.path()));
        later.read(BTreeSet::from([place("key"), place("other")]));
        assert_eq!(texts(&later), ["made-up\n key"]);
        assert!(!later.standing(&place("other")).is_set);
        later.change(place("key"), None);
        assert!(carry_out(&mut later));
        assert_eq!(later.standing(&place("key")), SecretStanding::default());
        assert!(
            !home
                .path()
                .join(FOLDER)
                .join("dev.example.one/key")
                .exists()
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::TempDir::new().expect("a directory");
        let folder = home.path().join(FOLDER);
        fs::create_dir(&folder).expect("one that is open to all");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("open it");
        let mut state = SecretState::in_data_home(Some(home.path()));
        state.enter(place("key"), KEY).expect("it");
        carry_out(&mut state);
        let mode = |path: &Path| fs::metadata(path).expect("it").permissions().mode() & 0o777;
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&folder.join("dev.example.one")), 0o700);
        assert_eq!(mode(&folder.join("dev.example.one/key")), 0o600);
    }

    #[test]
    fn one_that_is_too_long_or_empty_is_refused_with_the_limit() {
        let mut state = SecretState::default();
        let most = "a".repeat(MAX_SECRET);
        assert!(state.enter(place("key"), &format!(" {most}\n")).is_ok());
        let refused = state.enter(place("key"), &format!("{most}a"));
        assert_eq!(
            refused.unwrap_err(),
            "It is longer than 64 KB, the most that can be kept."
        );
        assert!(state.enter(place("key"), " \n").is_err());
    }

    #[test]
    fn a_failure_is_told_and_what_was_kept_stays() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        state.enter(place("key"), KEY).expect("it");
        carry_out(&mut state);
        let folder = home.path().join(FOLDER);
        let aside = home.path().join("aside");
        fs::rename(&folder, &aside).expect("move it");
        fs::write(&folder, "in the way").expect("a file");

        state.enter(place("key"), "another key").expect("it");
        assert!(!carry_out(&mut state));
        let standing = state.standing(&place("key"));
        assert!(standing.is_set && !standing.is_changing);
        let problem = standing.problem.expect("why");
        assert!(
            problem.starts_with("It could not be saved: ") && !problem.contains("another key"),
            "{problem}"
        );
        state.change(place("key"), None);
        assert!(!carry_out(&mut state));
        let problem = state.standing(&place("key")).problem.expect("why");
        assert!(problem.contains("so it is still kept"), "{problem}");
        assert_eq!(texts(&state), [KEY]);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_told_of_without_what_is_in_it() {
        let home = tempfile::TempDir::new().expect("a directory");
        let files = SecretFiles::in_data_home(home.path());
        let folder = files.folder("dev.example.one").expect("a folder");
        fs::create_dir_all(&folder).expect("the folder");
        fs::write(folder.join("key"), [b'k', 0xff]).expect("no text");
        fs::write(folder.join("long"), "a".repeat(MAX_SECRET + 1)).expect("too much");
        let mut state = SecretState::in_data_home(Some(home.path()));
        state.read(BTreeSet::from([place("key"), place("long")]));
        for (key, why) in [("key", "it is not text"), ("long", "larger than 64 KB")] {
            let standing = state.standing(&place(key));
            assert!(!standing.is_set);
            assert!(standing.problem.is_some_and(|said| said.contains(why)));
        }
    }

    #[test]
    fn no_name_leaves_the_folder() {
        let home = tempfile::TempDir::new().expect("a directory");
        let files = SecretFiles::in_data_home(home.path());
        for name in [
            "", ".", "..", "../x", "a/b", "a\\b", "c:", "nul", "com1.x", "a.",
        ] {
            assert!(files.folder(name).is_none(), "{name}");
            let place = ("dev.example.one".to_owned(), name.to_owned());
            let secret = Secret::entered(KEY).expect("a secret");
            assert!(files.save(&place, &secret).is_err(), "{name}");
        }
        assert!(!home.path().join(FOLDER).exists());
    }

    #[test]
    fn the_secrets_of_one_plugin_go_and_those_of_others_stay() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        let other = ("dev.example.two".to_owned(), "key".to_owned());
        for place in [place("key"), place("old"), other.clone()] {
            state.enter(place, KEY).expect("it");
        }
        carry_out(&mut state);
        let files = state.files.clone().expect("the files");
        assert_eq!(files.keys_of("dev.example.one").unwrap(), ["key", "old"]);
        files.delete_all_of("dev.example.one").expect("deleted");
        state.forget("dev.example.one");
        assert!(files.keys_of("dev.example.one").unwrap().is_empty());
        assert!(state.standing(&other).is_set);
        assert_eq!(files.keys_of("dev.example.two").unwrap(), ["key"]);
    }
}
