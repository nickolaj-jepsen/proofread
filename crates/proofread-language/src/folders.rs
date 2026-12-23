//! Where the copies of revisions are.
//!
//! Tools remember what they built by its path, so the paths have to be the same
//! from one start of Proofread to the next, and still no two processes may share
//! one. Each holds a numbered folder of `trees` for itself, the first that is
//! free, by a lock on the file beside it that the system lets go of however the
//! process ends. One Proofread alone therefore always has `trees/0`, a second
//! beside it `trees/1`, and what is in a folder nobody holds is left over.

use std::collections::HashSet;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

const MOST_PROCESSES: usize = 256;

pub(crate) struct Slot {
    folder: PathBuf,
    /// The folders that are used, or could not be removed.
    taken: Mutex<HashSet<PathBuf>>,
    _lock: File,
}

impl Slot {
    /// The first folder that is free, empty. What other processes left behind
    /// is removed.
    pub(crate) fn claim(cache: &Path) -> Result<Arc<Self>, String> {
        let failed = |error: io::Error| {
            format!(
                "The code could not be copied to {}: {error}.",
                cache.display()
            )
        };
        let trees = cache.join("trees");
        create_private(&trees).map_err(failed)?;
        let trees = plain(fs::canonicalize(&trees).map_err(failed)?);
        let mut claimed = None;
        let mut kept_out = None;
        for number in 0..MOST_PROCESSES {
            let lock = trees.join(format!("{number}.lock"));
            if claimed.is_some() && !lock.exists() {
                break;
            }
            let lock = match try_lock(&lock) {
                Ok(Some(lock)) => lock,
                Ok(None) => continue,
                Err(_) if claimed.is_some() => continue,
                Err(error) => return Err(failed(error)),
            };
            let folder = trees.join(number.to_string());
            // Something may still use what is in it. The next number does then.
            if let Err(error) = remove(&folder) {
                kept_out = Some(error);
                continue;
            }
            if claimed.is_none() {
                claimed = Some((folder, lock));
            }
        }
        let (folder, lock) = claimed.ok_or_else(|| {
            kept_out.map_or_else(
                || "Too many Proofreads are running at once.".to_owned(),
                failed,
            )
        })?;
        create_private(&folder).map_err(failed)?;
        Ok(Arc::new(Self {
            folder,
            taken: Mutex::default(),
            _lock: lock,
        }))
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }
}

/// An empty folder of its own, removed when nothing uses it any more.
pub(crate) struct Folder {
    path: PathBuf,
    slot: Arc<Slot>,
}

impl Folder {
    /// `<parent>/<name>-<number>` with the lowest number that is free, so that
    /// the same work is done at the same place again.
    pub(crate) fn claim(slot: &Arc<Slot>, parent: &Path, name: &str) -> Result<Self, String> {
        let path = {
            let mut taken = slot.taken.lock().unwrap_or_else(PoisonError::into_inner);
            let path = (0..)
                .map(|number: usize| parent.join(format!("{name}-{number}")))
                .find(|path| !taken.contains(path))
                .ok_or("No folder is free.")?;
            taken.insert(path.clone());
            path
        };
        let folder = Self {
            path,
            slot: Arc::clone(slot),
        };
        create_private(&folder.path)
            .map_err(|error| format!("{} could not be made: {error}.", folder.path.display()))?;
        Ok(folder)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // One that is still there keeps its number, so that nothing old is
        // taken for new.
        if remove(&self.path).is_ok() {
            self.slot
                .taken
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.path);
        }
    }
}

/// A folder that stays from one start to the next.
pub(crate) struct Kept {
    path: PathBuf,
    /// With others that use one, so that none is removed meanwhile.
    _lock: Option<File>,
}

const KEPT_FOR: Duration = Duration::from_hours(30 * 24);

impl Kept {
    /// `<cache>/kept/<repository>/<name>`. It waits for one that is removing
    /// others.
    pub(crate) fn claim(cache: &Path, repository: &str, name: &str) -> Result<Self, String> {
        let all = cache.join("kept");
        let folder = all.join(short_name(repository)).join(name);
        let failed = |error| format!("{} could not be made: {error}.", folder.display());
        create_private(&all).map_err(failed)?;
        // Where there are no locks nothing is removed either.
        let lock = open_lock(&all.join(KEPT_LOCK)).map_err(failed)?;
        let lock = lock.lock_shared().is_ok().then_some(lock);
        create_private(&folder).map_err(failed)?;
        open_lock(&last_used(&folder))
            .and_then(|stamp| stamp.set_modified(SystemTime::now()))
            .map_err(failed)?;
        Ok(Self {
            path: plain(fs::canonicalize(&folder).map_err(failed)?),
            _lock: lock,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

const KEPT_LOCK: &str = "in-use.lock";

/// A file whose time says when a folder was last claimed. Not in the folder,
/// where a server may write.
fn last_used(folder: &Path) -> PathBuf {
    folder.with_extension("used")
}

/// Removes what was kept and not used for a month, unless something kept is used
/// now: then another start will.
pub(crate) fn clear_kept(cache: &Path) {
    let all = cache.join("kept");
    if !all.exists() {
        return;
    }
    let Ok(Some(_lock)) = try_lock(&all.join(KEPT_LOCK)) else {
        return;
    };
    for repository in folders_in(&all) {
        for folder in folders_in(&repository) {
            let stamp = last_used(&folder);
            let used = fs::metadata(&stamp).or_else(|_| fs::metadata(&folder));
            let is_old = used
                .and_then(|used| used.modified())
                .is_ok_and(|used| used.elapsed().is_ok_and(|age| age > KEPT_FOR));
            if is_old && remove(&folder).is_ok() {
                fs::remove_file(&stamp).ok();
            }
        }
        // Only when it is empty.
        fs::remove_dir(&repository).ok();
    }
}

fn folders_in(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|it| it.is_dir()))
        .map(|entry| entry.path())
}

/// `None` while another process, or another part of this one, has it.
fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = open_lock(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

pub(crate) fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// A server may still be ending, or have left folders that nobody may write to.
fn remove(folder: &Path) -> io::Result<()> {
    let mut last = Ok(());
    for _ in 0..5 {
        last = match fs::remove_dir_all(folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => return Ok(()),
        };
        make_writable(folder);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    last
}

fn make_writable(folder: &Path) {
    if !fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir()) {
        return;
    }
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        #[cfg(unix)]
        {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            fs::set_permissions(&folder, mode).ok();
        }
        let entries = fs::read_dir(&folder).into_iter().flatten().flatten();
        folders.extend(
            entries
                .filter(|entry| entry.file_type().is_ok_and(|it| it.is_dir()))
                .map(|entry| entry.path()),
        );
    }
}

/// As others write it: Windows puts `\\?\` before a path that was looked up.
pub(crate) fn plain(path: PathBuf) -> PathBuf {
    if cfg!(windows)
        && let Some(rest) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"))
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    path
}

/// The same in every version of Proofread, which a hash of the standard library
/// is not.
pub(crate) fn short_name(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_alone_has_the_same_paths_at_every_start() {
        let cache = tempfile::tempdir().unwrap();
        let path = || {
            let slot = Slot::claim(cache.path()).unwrap();
            let folder = Folder::claim(&slot, slot.folder(), "a").unwrap();
            folder.path().to_owned()
        };
        assert_eq!(path(), path());
    }

    #[test]
    fn two_at_once_have_folders_of_their_own_and_only_leftovers_go() {
        let cache = tempfile::tempdir().unwrap();
        let first = Slot::claim(cache.path()).unwrap();
        fs::write(first.folder().join("live"), "").unwrap();
        // As a process that was killed leaves it: its lock is free.
        let left = cache.path().join("trees/1");
        fs::create_dir_all(left.join("old")).unwrap();
        fs::write(cache.path().join("trees/1.lock"), "").unwrap();
        let left_later = cache.path().join("trees/2");
        fs::create_dir_all(left_later.join("old")).unwrap();
        fs::write(cache.path().join("trees/2.lock"), "").unwrap();

        let second = Slot::claim(cache.path()).unwrap();
        assert_ne!(first.folder(), second.folder());
        assert!(first.folder().join("live").exists());
        assert!(!left.join("old").exists());
        assert!(!left_later.exists());
    }

    #[test]
    fn a_leftover_that_cannot_be_removed_stops_nobody() {
        // A file is no folder that can be removed.
        for left in ["0", "1"] {
            let cache = tempfile::tempdir().unwrap();
            fs::create_dir(cache.path().join("trees")).unwrap();
            fs::write(cache.path().join("trees").join(left), "").unwrap();
            fs::write(cache.path().join("trees/1.lock"), "").unwrap();
            fs::create_dir(cache.path().join("trees/2.lock")).unwrap();
            let slot = Slot::claim(cache.path()).unwrap();
            assert!(!slot.folder().ends_with(left));
            assert_eq!(fs::read_dir(slot.folder()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_number_is_free_again_once_its_folder_is_gone() {
        let cache = tempfile::tempdir().unwrap();
        let slot = Slot::claim(cache.path()).unwrap();
        let first = Folder::claim(&slot, slot.folder(), "a").unwrap();
        let second = Folder::claim(&slot, slot.folder(), "a").unwrap();
        let (one, two) = (first.path().to_owned(), second.path().to_owned());
        assert_ne!(one, two);
        fs::write(one.join("file"), "").unwrap();
        drop(first);
        assert!(!one.exists() && two.exists());
        let again = Folder::claim(&slot, slot.folder(), "a").unwrap();
        assert_eq!(again.path(), one);
        assert_eq!(fs::read_dir(&one).unwrap().count(), 0);
    }

    #[test]
    fn what_was_not_used_for_a_month_goes_unless_something_is_used() {
        let cache = tempfile::tempdir().unwrap();
        let claim = |repository: &str| Kept::claim(cache.path(), repository, "go").unwrap();
        let path = |repository: &str| claim(repository).path().to_owned();
        let age = |repository: &str, days: u64| {
            let stamp = open_lock(&last_used(&path(repository))).unwrap();
            let time = SystemTime::now() - Duration::from_hours(days * 24);
            stamp.set_modified(time).unwrap();
        };
        let (old, recent) = (path("old"), path("recent"));
        fs::create_dir(old.join("module")).unwrap();
        fs::write(old.join("module/file"), "").unwrap();
        age("old", 31);
        age("recent", 29);

        let used = claim("used");
        clear_kept(cache.path());
        assert!(old.exists(), "a server may be using any of them");

        drop(used);
        clear_kept(cache.path());
        assert!(!old.parent().unwrap().exists());
        assert!(recent.exists() && path("used").exists());

        age("recent", 31);
        assert_eq!(path("recent"), recent);
        clear_kept(cache.path());
        assert!(recent.exists(), "it was used just now");
    }

    #[test]
    fn nothing_is_made_by_looking_for_what_to_remove() {
        let cache = tempfile::tempdir().unwrap();
        clear_kept(cache.path());
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn folders_are_the_owners_alone_and_go_even_when_locked_against_writing() {
        use std::os::unix::fs::PermissionsExt;
        let cache = tempfile::tempdir().unwrap();
        let slot = Slot::claim(cache.path()).unwrap();
        let folder = Folder::claim(&slot, slot.folder(), "a").unwrap();
        let path = folder.path().to_owned();
        for folder in [&path, slot.folder(), &cache.path().join("trees")] {
            let mode = fs::metadata(folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", folder.display());
        }
        fs::create_dir(path.join("module")).unwrap();
        fs::write(path.join("module/file"), "").unwrap();
        fs::set_permissions(path.join("module"), PermissionsExt::from_mode(0o500)).unwrap();
        drop(folder);
        assert!(!path.exists());
    }
}
