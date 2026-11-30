//! Where a review's private files live on this device.
//!
//! Drafts, coverage and publication history each keep one file per review in a
//! directory beside the workspace file. The name is a digest of the review's
//! key, so it is always a safe, bounded file name; the key itself is stored
//! inside the file and checked on reading. The names are a promise to earlier
//! builds: changing the digest or the layout would orphan what is on disk.

use std::path::PathBuf;

use proofread_review::ReviewKey;

use crate::state::StateStore;

/// One directory holding one file per review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewFiles {
    directory: PathBuf,
}

impl ReviewFiles {
    /// The directory called `name` beside the workspace file of `state`, so one
    /// state directory holds every store and a host that supplies no state
    /// keeps none.
    pub(crate) fn beside(state: &StateStore, name: &str) -> Self {
        let directory = state
            .path()
            .parent()
            .map_or_else(|| PathBuf::from(name), |parent| parent.join(name));
        Self { directory }
    }

    /// The directory itself, for a store that keeps its files in one place.
    #[cfg(test)]
    pub(crate) fn in_directory(directory: &std::path::Path) -> Self {
        Self {
            directory: directory.to_path_buf(),
        }
    }

    /// Every `.json` file in the directory, stray temporary files left out.
    pub(crate) fn entries(&self) -> Vec<PathBuf> {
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
    pub(crate) fn path(&self, key: &ReviewKey, extension: &str) -> PathBuf {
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
