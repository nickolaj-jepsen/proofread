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
        for number in 0..MOST_PROCESSES {
            let lock = trees.join(format!("{number}.lock"));
            if claimed.is_some() && !lock.exists() {
                break;
            }
            let Some(lock) = try_lock(&lock).map_err(failed)? else {
                continue;
            };
            let folder = trees.join(number.to_string());
            remove(&folder).map_err(failed)?;
            if claimed.is_none() {
                claimed = Some((folder, lock));
            }
        }
        let (folder, lock) =
            claimed.ok_or_else(|| "Too many Proofreads are running at once.".to_owned())?;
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

/// `None` while another process, or another part of this one, has it.
fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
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
