//! Atomic file replacement and bounded reading, shared by every owner that
//! keeps a document on disk.
//!
//! A torn write can lose the latest change but never the file already there.

use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Write `bytes` over `path` without ever leaving it half written.
pub fn replace_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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

/// The most bytes a coverage document or the preferences document may hold:
/// the bound both pass to [`read_bounded`]. The coverage store also refuses to
/// write past it; the preferences document is only read.
pub const DOCUMENT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// The text of `path`, or nothing when it cannot be opened, is not UTF-8, or
/// holds more than `limit` bytes.
///
/// The read is bounded before allocating: a file that grew past the cap is
/// refused even if it looked small a moment ago.
pub fn read_bounded(path: &Path, limit: usize) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut text).ok()?;
    (text.len() <= limit).then_some(text)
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
}
