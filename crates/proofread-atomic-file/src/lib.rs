use std::fs::Permissions;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn replace_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    replace(path, bytes, None)
}

/// Only the current user may read or write the new file.
pub fn replace_privately(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    replace(path, bytes, private())
}

#[cfg(unix)]
fn private() -> Option<Permissions> {
    use std::os::unix::fs::PermissionsExt as _;
    Some(Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn private() -> Option<Permissions> {
    None
}

/// For a file that somebody else made: the new one takes its permissions.
pub fn replace_keeping_permissions(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let permissions = match std::fs::metadata(path) {
        Ok(found) => Some(found.permissions()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    replace(path, bytes, permissions)
}

fn replace(path: &Path, bytes: &[u8], permissions: Option<Permissions>) -> std::io::Result<()> {
    static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

    let Some(parent) = path.parent() else {
        return Err(std::io::Error::other("the state file has no directory"));
    };
    let Some(name) = path.file_name() else {
        return Err(std::io::Error::other("the state file has no name"));
    };
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.write_all(bytes)?;
        // The bytes are on disk before the rename publishes them.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return written;
    }
    // Make the rename itself durable. A directory that cannot be synced does
    // not undo the replacement that already happened.
    if let Ok(directory) = std::fs::File::open(parent) {
        let _ = directory.sync_all();
    }
    Ok(())
}

pub const DOCUMENT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// The read is bounded before allocating: a file that grew past the cap is
/// refused even if it looked small a moment ago.
pub fn read_bounded(path: &Path, limit: usize) -> Option<String> {
    read_text(path, limit).ok().flatten()
}

/// As [`read_bounded`], and says why not. A file that does not exist is `None`.
pub fn read_text(path: &Path, limit: usize) -> std::io::Result<Option<String>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut text)?;
    if text.len() > limit {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_file_is_created_and_then_replaced_whole() {
        let directory = TempDir::new().expect("a temporary directory");
        let file = directory.path().join("nested/document.json");
        replace_atomically(&file, b"first").expect("creates the directory and file");
        replace_atomically(&file, b"second").expect("replaces it");
        assert_eq!(std::fs::read(&file).expect("readable"), b"second");
        let leftovers = std::fs::read_dir(file.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1, "no temporary file is left behind");
    }

    #[test]
    fn a_failed_replacement_keeps_the_old_file_and_leaves_no_temporary() {
        let directory = TempDir::new().expect("a temporary directory");
        let file = directory.path().join("document.json");
        replace_atomically(&file, b"kept").expect("written");
        assert!(replace_atomically(&file.join("inside"), b"lost").is_err());
        assert_eq!(std::fs::read(&file).expect("readable"), b"kept");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_replacement_can_keep_the_permissions_of_the_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = TempDir::new().expect("a temporary directory");
        let file = directory.path().join("document.json");
        replace_keeping_permissions(&file, b"first").expect("creates the file");
        for mode in [0o600, 0o664] {
            std::fs::set_permissions(&file, Permissions::from_mode(mode)).unwrap();
            replace_keeping_permissions(&file, b"second").expect("replaces it");
            let kept = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(kept & 0o777, mode);
        }
        assert_eq!(std::fs::read(&file).expect("readable"), b"second");
    }

    #[cfg(unix)]
    #[test]
    fn a_private_replacement_is_private_whatever_the_file_was() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = TempDir::new().expect("a temporary directory");
        let file = directory.path().join("document.json");
        for _ in 0..2 {
            replace_privately(&file, b"mine").expect("written");
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            std::fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
        }
    }

    #[test]
    fn a_path_with_no_directory_or_name_is_refused() {
        assert!(replace_atomically(Path::new("/"), b"x").is_err());
    }

    #[test]
    fn a_file_of_exactly_the_limit_is_read_and_one_byte_more_is_refused() {
        let directory = TempDir::new().expect("a temporary directory");
        let file = directory.path().join("document.json");
        std::fs::write(&file, "12345").unwrap();
        assert_eq!(read_bounded(&file, 5).as_deref(), Some("12345"));
        std::fs::write(&file, "123456").unwrap();
        assert_eq!(read_bounded(&file, 5), None);
    }

    #[test]
    fn a_missing_file_is_told_from_one_that_cannot_be_read() {
        let directory = TempDir::new().expect("a temporary directory");
        let file = directory.path().join("document.json");
        assert_eq!(read_text(&file, 5).unwrap(), None);
        std::fs::write(&file, "123456").unwrap();
        assert!(read_text(&file, 5).is_err());
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert!(read_text(&file, 5).is_err());
        assert!(read_text(directory.path(), 5).is_err());
    }
}
