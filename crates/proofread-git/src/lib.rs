mod branch;
mod checkout;
mod commit;
mod copies;
mod fetch;
mod fetch_revisions;
mod file_history;
mod history;
mod navigation;
mod nearby;
mod open;
mod problem;
mod raw_path;
mod remotes;
mod revision;
mod search;
mod snapshot;
mod time;
mod uncommitted;
pub mod wire_path;

pub use branch::{
    BranchHolding, BranchRequest, BranchTips, CommitHolding, NewSince, TipMove, check_branch_tips,
    commits_between, pin_revision, read_branch_comparison, read_commit_holding, read_new_since,
};
pub use checkout::{CheckoutOutcome, CheckoutRequest, checkout_branch};
pub use commit::{
    CommitDescription, CommitMetadata, CommitReview, ComparisonBase, ComparisonParent, WholeSide,
    describe_commit, read_commit, read_commit_based, read_side_content, read_whole_side,
};
pub use copies::{Cleared, Copies, CopyInUse, OldCopies, clear_copies, read_copies, use_copy};
pub use fetch::{FetchOutcome, FetchSummary, fetch_repository, fetch_repository_checked};
pub use fetch_revisions::fetch_revisions;
pub use file_history::{
    FILE_HISTORY_LIMIT, FileHistoryChange, FileHistoryChangeKind, FileHistoryEntry,
    FileHistoryPage, FileHistoryPath, MAX_FILE_HISTORY_LIMIT, read_file_history,
    read_file_history_after,
};
pub use history::{
    CommitRef, HISTORY_PAGE_SIZE, HiddenRefs, HistoryEntry, HistoryPage, HistoryScope,
    MAX_FILE_COUNTS, RefKind, RefTip, count_files, read_history, read_history_at, read_ref_tips,
};
pub use navigation::{
    BRANCH_ACTIVITY_LIMIT, BranchActivity, NavigationCatalog, WorktreeEntry, read_navigation,
};
pub use nearby::{NEARBY_ENTRY_LIMIT, Nearby, NearbyRepository, nearby};
pub use open::{HeadState, MAX_PEER_PATH_BYTES, RepositoryOpen, RepositorySummary, open};
pub use problem::Problem;
pub use remotes::{RemoteAddress, read_remotes, web_address, without_credentials};
pub use revision::{WrittenTree, read_tree_file, tree_in, tree_of, write_tree};
pub use search::{
    HISTORY_SEARCH_LIMIT, HistoryMatch, HistorySearch, HistorySearchPage, MAX_QUERY_BYTES,
    MAX_REVIEWS, search_history,
};
pub use snapshot::{check_uncommitted, is_uncommitted_name, snapshot_uncommitted};
pub use uncommitted::{
    UncommittedChanges, UncommittedReview, UncommittedSide, read_uncommitted,
    read_uncommitted_side, uncommitted_id,
};

use proofread_comparison::ComparisonId;

pub use proofread_comparison::MAX_TEXT_SIDE_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct RepositoryId(String);

impl RepositoryId {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn on_host(&self, host: &str) -> Self {
        Self(format!("ssh://{host}{}", self.0))
    }

    pub fn host(&self) -> Option<&str> {
        Self::host_named(&self.0)
    }

    pub fn host_named(identity: &str) -> Option<&str> {
        let rest = identity.strip_prefix("ssh://")?;
        let end = rest.find('/')?;
        (end > 0).then(|| &rest[..end])
    }
}

impl std::fmt::Display for RepositoryId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub fn commit_comparison_id(oid: &str) -> ComparisonId {
    ComparisonId::new(format!("git/{oid}"))
}
