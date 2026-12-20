//! What a person enters for a plugin and nobody else is to read.
//!
//! Each is one file that only they can read, outside the preferences. Its text
//! goes to the plugin it was entered for and nowhere else: no type here that
//! holds it can be printed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use proofread_atomic_file::{delete_leftovers, read_text, replace_privately, replaced_by};

use crate::removal::delete_all_of;
use crate::secret_files::shown;

const FOLDER: &str = "plugin-secrets";

/// Long tokens and the keys of several lines fit.
pub(crate) const MAX_SECRET: usize = 64 * 1024;

/// Another window can be saving one just now.
const STILL_SAVING: Duration = Duration::from_secs(60);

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
    /// Others on this computer may be able to read it, as `problem` says.
    pub is_exposed: bool,
    /// Why it could not be read, saved or removed, in a sentence.
    pub problem: Option<String>,
    /// Set where `managed.json` says which file it is in. Then nothing can be
    /// entered for it.
    pub file: Option<SecretFile>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretFile {
    /// As it was declared. None for what is not a full path.
    pub path: Option<String>,
    /// It was not read yet.
    pub is_being_read: bool,
    /// One that was entered is kept as well, and not used.
    pub has_entered: bool,
}

/// A path that was declared, and what was there.
struct FromFile {
    path: String,
    read: Option<Result<Secret, String>>,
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
        let file = self.file(place)?;
        // A crash while it was saved can have left a copy that nothing shows.
        // It is tried again whenever the secret is read, saved or removed.
        delete_leftovers(&file, STILL_SAVING).ok();
        let text = read_text(&file, MAX_SECRET)?;
        Ok(text.and_then(|text| Secret::entered(&text).ok()))
    }

    /// A backup or a copy can have come back with other permissions.
    fn make_private(&self, place: &Place) -> io::Result<()> {
        let file = self.file(place)?;
        make_private(&self.0, 0o700)?;
        file.parent()
            .map_or(Ok(()), |folder| make_private(folder, 0o700))?;
        make_private(&file, 0o600)
    }

    fn save(&self, place: &Place, secret: &Secret) -> io::Result<()> {
        let file = self.file(place)?;
        create_private(&self.0)?;
        file.parent().map_or(Ok(()), create_private)?;
        delete_leftovers(&file, Duration::ZERO)?;
        replace_privately(&file, secret.text().as_bytes())
    }

    pub(crate) fn delete(&self, place: &Place) -> io::Result<()> {
        let file = self.file(place)?;
        delete_leftovers(&file, Duration::ZERO)?;
        match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The keys of what is kept for a plugin, also those it no longer declares
    /// and those a save that was interrupted left a copy of.
    pub(crate) fn keys_of(&self, plugin: &str) -> io::Result<Vec<String>> {
        let Some(folder) = self.folder(plugin) else {
            return Ok(Vec::new());
        };
        let inside = match fs::read_dir(folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            inside => inside?,
        };
        let names = inside.map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()));
        let names: Vec<String> = names.collect::<io::Result<_>>()?;
        let keys = names.iter().map(|name| replaced_by(name).unwrap_or(name));
        let keys: BTreeSet<&str> = keys.filter(|key| is_name(key)).collect();
        Ok(keys.into_iter().map(str::to_owned).collect())
    }

    /// Whoever something is kept for, in folders of their own.
    pub(crate) fn plugins(&self) -> io::Result<Vec<String>> {
        if !fs::symlink_metadata(&self.0)?.is_dir() {
            return Ok(Vec::new());
        }
        let mut plugins = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let name = entry.file_name().into_string().ok();
            if let Some(name) = name.filter(|name| is_name(name))
                && entry.file_type()?.is_dir()
            {
                plugins.push(name);
            }
        }
        plugins.sort();
        Ok(plugins)
    }

    /// Only goes when nothing is in it.
    pub(crate) fn forget_empty(&self, plugin: &str) {
        self.folder(plugin).map(fs::remove_dir);
    }

    pub(crate) fn delete_all_of(&self, plugin: &str) -> Result<(), String> {
        self.folder(plugin)
            .map_or(Ok(()), |folder| delete_all_of(&self.0, &folder))
    }
}

/// Whether this is the name of one file in its folder.
fn is_name(name: &str) -> bool {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
    let stem = name.split('.').next().unwrap_or_default();
    let is_device = ["con", "prn", "aux", "nul"].contains(&stem)
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|last: char| last.is_ascii_digit()));
    !name.is_empty()
        && name.bytes().all(is_plain)
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !(cfg!(windows) && is_device)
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

/// From here on nobody else can read the file or look into the folder.
#[cfg(unix)]
fn make_private(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if fs::metadata(path)?.permissions().mode() & 0o077 == 0 {
        return Ok(());
    }
    // What it leads to is not for Proofread to change.
    if fs::symlink_metadata(path)?.is_symlink() {
        let why = format!("{} is a link to a place open to them", path.display());
        return Err(io::Error::other(why));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn make_private(_: &Path, _: u32) -> io::Result<()> {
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
    /// What others on this computer may be able to read.
    exposed: BTreeSet<Place>,
    /// What is kept though no plugin declares it now.
    unasked: BTreeSet<Place>,
    /// What is read from a file of somebody else in place of what is kept.
    from_files: BTreeMap<Place, FromFile>,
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

    /// Takes up what is on disk for these, but for what is being changed, and
    /// finds what else is kept for the plugins.
    pub(crate) fn read<'a>(
        &mut self,
        plugins: impl IntoIterator<Item = &'a str>,
        places: BTreeSet<Place>,
    ) {
        let Some(files) = self.files.clone() else {
            return;
        };
        let kept = plugins.into_iter().flat_map(|plugin| {
            let keys = files.keys_of(plugin).unwrap_or_default();
            keys.into_iter().map(|key| (plugin.to_owned(), key))
        });
        self.unasked = kept.filter(|place| !places.contains(place)).collect();
        for place in places {
            if self.is_changing(&place) {
                continue;
            }
            self.problems.remove(&place);
            self.exposed.remove(&place);
            match files.read(&place) {
                Ok(Some(secret)) => {
                    if let Err(error) = files.make_private(&place) {
                        let why =
                            format!("Others on this computer may be able to read it: {error}.");
                        self.problems.insert(place.clone(), why);
                        self.exposed.insert(place.clone());
                    }
                    self.kept.insert(place, secret);
                }
                Ok(None) => {
                    self.kept.remove(&place);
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

    /// From now on these are read from the files with these paths, and no
    /// others are.
    pub(crate) fn point_to_files(&mut self, paths: BTreeMap<Place, String>) {
        let mut before = std::mem::take(&mut self.from_files);
        let from_files = paths.into_iter().map(|(place, path)| {
            let known = before.remove(&place).filter(|known| known.path == path);
            (place, known.unwrap_or(FromFile { path, read: None }))
        });
        self.from_files = from_files.collect();
    }

    pub(crate) fn paths(&self) -> Vec<(Place, String)> {
        let paths = self.from_files.iter();
        paths
            .map(|(place, from)| (place.clone(), from.path.clone()))
            .collect()
    }

    /// Takes up what was in the files, unless the path is another by now. Tells
    /// whether anything is different.
    pub(crate) fn take_up_files(
        &mut self,
        read: Vec<(Place, String, Result<Secret, String>)>,
    ) -> bool {
        let mut is_changed = false;
        for (place, path, read) in read {
            let from = self.from_files.get_mut(&place);
            if let Some(from) = from.filter(|from| from.path == path)
                && from.read.as_ref() != Some(&read)
            {
                from.read = Some(read);
                is_changed = true;
            }
        }
        is_changed
    }

    pub(crate) fn is_from_file(&self, place: &Place) -> bool {
        self.from_files.contains_key(place)
    }

    pub(crate) fn standing(&self, place: &Place) -> SecretStanding {
        if let Some(from) = self.from_files.get(place) {
            return SecretStanding {
                is_set: matches!(from.read, Some(Ok(_))),
                problem: from.read.as_ref().and_then(|read| read.clone().err()),
                file: Some(SecretFile {
                    path: shown(&from.path).map(str::to_owned),
                    is_being_read: from.read.is_none(),
                    has_entered: self.kept.contains_key(place),
                }),
                ..SecretStanding::default()
            };
        }
        SecretStanding {
            is_set: self.kept.contains_key(place),
            is_changing: self.is_changing(place),
            is_exposed: self.exposed.contains(place),
            problem: self.problems.get(place).cloned(),
            file: None,
        }
    }

    pub(crate) fn is_unasked(&self, place: &Place) -> bool {
        self.unasked.contains(place)
    }

    pub(crate) fn unasked_of(&self, plugin: &str) -> impl Iterator<Item = &str> {
        let its = self.unasked.iter().filter(move |(of, _)| of == plugin);
        its.map(|(_, key)| key.as_str())
    }

    /// What was entered never stands in for a file that cannot be read.
    pub(crate) fn of(&self, plugin: &str) -> BTreeMap<String, Secret> {
        let entered = self.kept.iter().filter(|(at, _)| !self.is_from_file(at));
        let from_files = self.from_files.iter();
        let read =
            from_files.filter_map(|(at, from)| Some((at, from.read.as_ref()?.as_ref().ok()?)));
        let its = entered.chain(read).filter(|((of, _), _)| of == plugin);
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
            if end.is_ok() {
                self.exposed.remove(&place);
                self.unasked.remove(&place);
            }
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
        self.exposed.retain(|(of, _)| of != plugin);
        self.unasked.retain(|(of, _)| of != plugin);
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

    fn read(state: &mut SecretState, keys: &[&str]) {
        let places = keys.iter().map(|key| place(key)).collect();
        state.read(["dev.example.one"], places);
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
        read(&mut later, &["key", "other"]);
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

    #[cfg(unix)]
    #[test]
    fn one_that_is_open_to_others_is_closed_when_it_is_read_or_said_to_be_open() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::TempDir::new().expect("a directory");
        let folder = home.path().join(FOLDER);
        let its = folder.join("dev.example.one");
        fs::create_dir_all(&its).expect("its folder");
        fs::write(its.join("key"), KEY).expect("a secret");
        let set_mode = |path: &Path, mode: u32| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("its mode");
        };
        let mode = |path: &Path| fs::metadata(path).expect("it").permissions().mode() & 0o777;
        for (path, open) in [(&folder, 0o755), (&its, 0o755), (&its.join("key"), 0o644)] {
            set_mode(path, open);
        }
        let mut state = SecretState::in_data_home(Some(home.path()));
        read(&mut state, &["key"]);
        let is_set = SecretStanding {
            is_set: true,
            ..SecretStanding::default()
        };
        assert_eq!(state.standing(&place("key")), is_set);
        assert_eq!((mode(&folder), mode(&its)), (0o700, 0o700));
        assert_eq!(mode(&its.join("key")), 0o600);

        let elsewhere = home.path().join("elsewhere");
        fs::write(&elsewhere, KEY).expect("a file that is not Proofread's");
        set_mode(&elsewhere, 0o644);
        fs::remove_file(its.join("key")).expect("make room");
        std::os::unix::fs::symlink(&elsewhere, its.join("key")).expect("a link");
        read(&mut state, &["key"]);
        let standing = state.standing(&place("key"));
        assert!(standing.is_set && standing.is_exposed);
        let problem = standing.problem.expect("why");
        assert!(problem.contains("may be able to read it: "), "{problem}");
        assert_eq!(mode(&elsewhere), 0o644, "it is left alone");
        state.enter(place("key"), KEY).expect("it");
        assert!(carry_out(&mut state));
        assert_eq!(state.standing(&place("key")), is_set);
        assert_eq!(mode(&its.join("key")), 0o600);
    }

    #[test]
    fn the_copy_an_interrupted_save_left_goes_with_the_next_change() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        let files = state.files.clone().expect("the files");
        let folder = files.folder("dev.example.one").expect("a folder");
        fs::create_dir_all(&folder).expect("the folder");
        let leave = |process: u32| {
            let left = folder.join(format!(".key.{process}.0.tmp"));
            fs::write(&left, KEY).expect("a copy");
            left
        };
        let left = leave(1);
        assert_eq!(files.keys_of("dev.example.one").unwrap(), ["key"]);
        read(&mut state, &["key"]);
        assert!(left.exists(), "it may be another window's");
        let long_ago = std::time::SystemTime::now() - 2 * STILL_SAVING;
        let file = fs::File::options().write(true).open(&left).expect("it");
        file.set_modified(long_ago).expect("its time");
        read(&mut state, &["key"]);
        assert!(!left.exists());

        for change in [Some("another"), None] {
            let left = leave(2);
            let secret = change.map(|text| Secret::entered(text).expect("a secret"));
            state.change(place("key"), secret);
            assert!(carry_out(&mut state));
            assert!(!left.exists(), "{change:?}");
        }
        assert_eq!(fs::read_dir(&folder).expect("the folder").count(), 0);
    }

    #[test]
    fn a_copy_that_cannot_be_deleted_makes_the_removal_fail() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        let files = state.files.clone().expect("the files");
        let folder = files.folder("dev.example.one").expect("a folder");
        fs::create_dir_all(folder.join(".key.1.0.tmp")).expect("one that is no file");
        state.change(place("key"), None);
        assert!(!carry_out(&mut state));
        let problem = state.standing(&place("key")).problem.expect("why");
        assert!(problem.contains("so it is still kept"), "{problem}");
    }

    #[test]
    fn what_is_kept_and_not_asked_for_is_known_until_it_is_removed() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        for key in ["key", "old"] {
            state.enter(place(key), KEY).expect("it");
        }
        carry_out(&mut state);
        read(&mut state, &["key"]);
        let unasked = |state: &SecretState| -> Vec<String> {
            let its = state.unasked_of("dev.example.one");
            its.map(str::to_owned).collect()
        };
        assert_eq!(unasked(&state), ["old"]);
        state.change(place("old"), None);
        assert!(carry_out(&mut state));
        assert!(unasked(&state).is_empty());
        read(&mut state, &["key"]);
        assert!(unasked(&state).is_empty());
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

    #[cfg(unix)]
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
        read(&mut state, &["key", "long"]);
        for (key, why) in [("key", "it is not text"), ("long", "larger than 64 KB")] {
            let standing = state.standing(&place(key));
            assert!(!standing.is_set);
            assert!(standing.problem.is_some_and(|said| said.contains(why)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn one_from_a_file_is_used_in_place_of_what_was_entered_which_stays() {
        let home = tempfile::TempDir::new().expect("a directory");
        let mut state = SecretState::in_data_home(Some(home.path()));
        state.enter(place("key"), KEY).expect("it");
        assert!(carry_out(&mut state));
        let point = |state: &mut SecretState, path: &str| {
            state.point_to_files(BTreeMap::from([(place("key"), path.to_owned())]));
        };
        let there = |path: &str, text: &str| {
            let read = Secret::entered(text).map_err(|_| "It is empty.".to_owned());
            vec![(place("key"), path.to_owned(), read)]
        };
        point(&mut state, "/run/key");
        assert!(
            texts(&state).is_empty(),
            "the entered one does not stand in"
        );
        let file = state.standing(&place("key")).file.expect("its file");
        assert_eq!(file.path.as_deref(), Some("/run/key"));
        assert!(file.is_being_read && file.has_entered);

        assert!(state.take_up_files(there("/run/key", "from a file")));
        assert!(!state.take_up_files(there("/run/key", "from a file")));
        assert!(!state.take_up_files(there("/run/old", "of an older path")));
        point(&mut state, "/run/key");
        assert_eq!(texts(&state), ["from a file"]);
        assert!(state.standing(&place("key")).is_set);

        assert!(state.take_up_files(there("/run/key", "")));
        assert!(texts(&state).is_empty());
        let standing = state.standing(&place("key"));
        assert_eq!(standing.problem.as_deref(), Some("It is empty."));
        assert!(!standing.is_set);

        point(&mut state, "a secret put in its place");
        let told = format!("{:?}", state.standing(&place("key")));
        assert!(!told.contains("put in its place"), "{told}");
        state.point_to_files(BTreeMap::new());
        assert_eq!(texts(&state), [KEY]);
    }

    #[test]
    fn no_name_leaves_the_folder() {
        let home = tempfile::TempDir::new().expect("a directory");
        let files = SecretFiles::in_data_home(home.path());
        for name in ["", ".", "..", "../x", "a/b", "a\\b", "c:", ".a", "a."] {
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
