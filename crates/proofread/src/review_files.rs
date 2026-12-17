use std::path::PathBuf;

use proofread_review_files::ReviewFiles;
use proofread_review_store::DraftStore;

use crate::state::StateStore;

pub(crate) fn beside(state: &StateStore, name: &str) -> ReviewFiles {
    let directory = state
        .path()
        .parent()
        .map_or_else(|| PathBuf::from(name), |parent| parent.join(name));
    ReviewFiles::in_directory(directory)
}

pub(crate) fn drafts(state: &StateStore) -> DraftStore {
    DraftStore::new(beside(state, DraftStore::DIRECTORY))
}

#[cfg(test)]
mod tests {
    use super::*;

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
