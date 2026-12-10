//! Where a review's private files live on this device.
//!
//! Drafts, coverage and publication history each keep one file per review in a
//! directory beside the workspace file. The name is a digest of the review's
//! key, so it is always a safe, bounded file name; the key itself is stored
//! inside the file and checked on reading. The names are a promise to earlier
//! builds: changing the digest or the layout would orphan what is on disk.

use std::path::PathBuf;

use proofread_review_id::ReviewKey;

/// One directory holding one file per review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewFiles {
    directory: PathBuf,
}

impl ReviewFiles {
    /// The files kept in `directory`. Composition decides where that is.
    pub fn in_directory(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// Every `.json` file in the directory, stray temporary files left out.
    pub fn entries(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
                    && path
                        .file_name()
                        .is_some_and(|name| !name.to_string_lossy().starts_with('.'))
            })
            .collect()
    }

    /// The file of `key` with `extension` (`json`, or `replies.json` for a
    /// sibling of the draft).
    pub fn path(&self, key: &ReviewKey, extension: &str) -> PathBuf {
        let name = format!("{}\u{1f}{}", key.source().as_str(), key.review().as_str());
        let high = digest(name.as_bytes(), 0xcbf2_9ce4_8422_2325);
        let low = digest(name.as_bytes(), 0x8422_2325_cbf2_9ce4);
        self.directory
            .join(format!("{high:016x}{low:016x}.{extension}"))
    }
}

/// FNV-1a over `bytes` from `seed`.
fn digest(bytes: &[u8], seed: u64) -> u64 {
    bytes.iter().fold(seed, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::ReviewFiles;
    use proofread_review_id::branch_draft_key;

    /// Pins what earlier builds wrote: a local repository's draft key, and the
    /// file that key names, for a fixed commondir. A remote repository's key is
    /// added beside this one; this one must never change.
    #[test]
    fn a_local_repositorys_draft_key_and_file_name_are_pinned() {
        let key = branch_draft_key("/work/project/.git", "main", "topic");
        assert_eq!(key.source().as_str(), "git//work/project/.git");
        assert_eq!(key.review().as_str(), "git/branch/main..topic");
        let files = ReviewFiles::in_directory("/state/drafts");
        assert_eq!(
            files.path(&key, "json"),
            std::path::PathBuf::from("/state/drafts/c21a3f4c44386294a4af1935a37cb6cf.json")
        );
    }
}
