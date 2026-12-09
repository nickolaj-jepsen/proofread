//! Where a review's private files live on this device: composition's half.
//!
//! Each per-review store keeps its files in a directory beside the workspace
//! file. Composition computes that directory from the state it was given and
//! hands it down; the file names inside it belong to
//! [`proofread_review_files::ReviewFiles`], the one implementation every store
//! shares, so the layout earlier builds wrote cannot diverge between them.

use std::path::PathBuf;

pub(crate) use proofread_review_files::ReviewFiles;
use proofread_review_store::DraftStore;

use crate::state::StateStore;

/// The directory called `name` beside the workspace file of `state`, so one
/// state directory holds every store and a host that supplies no state keeps
/// none.
pub(crate) fn beside(state: &StateStore, name: &str) -> ReviewFiles {
    let directory = state
        .path()
        .parent()
        .map_or_else(|| PathBuf::from(name), |parent| parent.join(name));
    ReviewFiles::in_directory(directory)
}

/// The private drafts that belong to the application state at `state`.
pub(crate) fn drafts(state: &StateStore) -> DraftStore {
    DraftStore::new(beside(state, DraftStore::DIRECTORY))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The directory is a promise to earlier builds: the drafts sit in
    /// `drafts/` beside the workspace file.
    #[test]
    fn a_stores_directory_is_beside_the_workspace_file() {
        assert_eq!(
            beside(
                &StateStore::at("/state/workspace.json"),
                DraftStore::DIRECTORY
            ),
            ReviewFiles::in_directory("/state/drafts")
        );
    }
}
