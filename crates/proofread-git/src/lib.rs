//! Proofread's local Git adapter.
//!
//! This crate is the only place that talks to Git. It reads a real repository
//! through [git2] (Rust bindings to libgit2, never the Git command line) and
//! returns owned, plain review data: a repository summary, bounded history
//! pages, one commit's metadata with its common-model [`Comparison`], and the
//! bounded history of one file across those commits. No Git handle, tree, diff,
//! or libgit2 type leaves this crate, so the review contracts and the
//! application never depend on Git.
//!
//! # Two writes, everything else a read
//!
//! Every operation here but two is a read of the object store: opening a
//! repository, listing the commits reachable from `HEAD` and every local or
//! locally cached remote-tracking ref, enumerating its existing worktrees,
//! comparing two trees, following one file's history through them, and
//! comparing a checkout's index and files with what it has committed (see
//! [`read_uncommitted`]). Reads never write the index, the working files, refs,
//! or `HEAD`; the adapter does not stage, commit, stash, branch, fetch, or push,
//! and the crate is built without network features. A root commit is compared
//! against libgit2's null tree, so reviewing it does not create the empty-tree
//! object either.
//!
//! The one write to what the reviewer has is [`checkout_branch`]: an explicit request to move one
//! existing checkout onto an existing local branch at the commit the caller was
//! shown. It creates no branch, worktree, or commit, fetches nothing, converts
//! no remote-tracking ref into a branch, and never forces, stashes, resets,
//! deletes, or rolls back. Its preconditions are stated with [`checkout_branch`];
//! a refusal leaves `HEAD`, refs, the index, and every working file as they
//! were.
//!
//! The other is [`snapshot_uncommitted`] (and [`check_uncommitted`], once files
//! under review changed): it keeps a copy of uncommitted files, so a review of
//! them has something to be pinned to, in a store of Proofread's own inside the
//! Git directory. Objects, refs, the index and working files stay as they were.
//!
//! Attribute lookup during diffing may read `.gitattributes` from the working
//! tree and the user's Git configuration; that is still a read, and it keeps
//! the diff honest about text/binary rules.
//!
//! # Threading
//!
//! libgit2 handles borrow the repository and are not `Send`. The application
//! runs these functions on a background thread, where each call opens its own
//! [`git2::Repository`], does its work, and drops it. Everything returned is
//! owned and `Send`, which is what lets the UI apply a result only when the
//! request that produced it is still current.
//!
//! # What a file side means
//!
//! A text side within [`MAX_TEXT_SIDE_BYTES`] carries its UTF-8 content as
//! [`Content::Text`]. A binary blob within
//! [`proofread_comparison::MAX_ARTIFACT_SIDE_BYTES`] is [`Content::Artifact`]: its
//! exact bytes under the one generic, source-neutral media type this adapter
//! declares (`application/octet-stream`, schema `git/blob`). The adapter never
//! guesses what those bytes mean; a comparison tool that accepts that source
//! media validates the format itself. Anything the adapter does not load — a
//! binary side over the artifact bound, a side whose bytes are larger than the
//! adapter reads, a submodule pointer, an unreadable object — is
//! [`Content::Unloaded`]: the side exists with a declared media type and its
//! real size (or no size when nobody could read it), and the built-in text tool
//! reports that it cannot present it instead of showing an empty change.
//!
//! Every present side also carries what the tree declares about it: the object
//! id it holds and its file mode. A presentation uses those to describe a
//! change Git records without a textual hunk — a pure rename, a mode-only
//! change, a submodule pointer — instead of drawing it as an empty diff.
//!
//! # Bounded rename detection
//!
//! `git_diff_find_similar` is the one libgit2 operation that reads blobs the
//! diff's own read cap does not bound: it loads every added and deleted
//! candidate whose declared sizes are within a factor of eight, ignoring
//! `max_size` and the binary flag. The adapter therefore runs a content
//! similarity pass only when every candidate side is within
//! [`MAX_TEXT_SIDE_BYTES`]; otherwise it asks libgit2 for exact object-id
//! matches only, which compares identifiers before any signature is computed.
//!
//! This is a per-commit decision, not a per-file one: one added or deleted side
//! over the bound (or with a size the object database cannot report) makes the
//! whole commit exact-only, so a small rename with edits in that same commit is
//! then reported as a delete plus an add instead of a rename. Object-identical
//! renames are still recognised at any size, and a look-alike oversized pair is
//! an honest delete and add rather than a guessed rename.
//!
//! # Paths and file identity
//!
//! Git paths are bytes and the review model speaks text, so this adapter
//! escapes a path losslessly for display: printable UTF-8 stays literal, `\`
//! and `"` are escaped, and a control byte or a byte that is not part of valid
//! UTF-8 becomes `\NNN`. Distinct byte paths therefore always have distinct
//! display paths, and a rename between two names that a lossy conversion would
//! collapse is still a rename. Ordinary paths are unchanged.
//!
//! A [`proofread_comparison::FileId`] is derived separately, from the raw paths a
//! file had and which of those sides exist, then hashed with Git's in-memory
//! object hashing (no object is written). It is not the display path: a
//! deleted path is not a file renamed onto it, so display text cannot be the
//! identity.

mod branch;
mod checkout;
mod commit;
mod file_history;
mod history;
mod navigation;
mod nearby;
mod open;
mod problem;
mod remotes;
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
    CommitDescription, CommitMetadata, CommitReview, ComparisonBase, ComparisonParent,
    describe_commit, read_commit, read_commit_based, read_side_content,
};
pub use file_history::{
    FILE_HISTORY_LIMIT, FileHistoryChange, FileHistoryChangeKind, FileHistoryEntry,
    FileHistoryPage, FileHistoryPath, MAX_FILE_HISTORY_LIMIT, read_file_history,
    read_file_history_after,
};
pub use history::{
    CommitRef, HISTORY_PAGE_SIZE, HiddenRefs, HistoryEntry, HistoryPage, HistoryScope, RefKind,
    RefTip, read_history, read_history_at, read_ref_tips,
};
pub use navigation::{
    BRANCH_ACTIVITY_LIMIT, BranchActivity, NavigationCatalog, WorktreeEntry, read_navigation,
};
pub use nearby::{NEARBY_ENTRY_LIMIT, Nearby, NearbyRepository, nearby};
pub use open::{HeadState, MAX_PEER_PATH_BYTES, RepositoryOpen, RepositorySummary, open};
pub use problem::Problem;
pub use remotes::{RemoteAddress, read_remotes, web_address, without_credentials};
pub use snapshot::{check_uncommitted, is_uncommitted_name, snapshot_uncommitted};
pub use uncommitted::{
    UncommittedChanges, UncommittedReview, UncommittedSide, read_uncommitted,
    read_uncommitted_side, uncommitted_id,
};

use proofread_comparison::ComparisonId;

/// The largest blob side this adapter reads into a review, in bytes: the bound
/// a serialized text side is held to.
///
/// A larger side is described instead of loaded, so opening a commit with a
/// large binary file never stalls on its content.
pub use proofread_comparison::MAX_TEXT_SIDE_BYTES;

/// The stable identity of an opened repository: the shared Git directory.
///
/// A repository and a worktree are separate concepts. This identity is
/// `Repository::commondir()` — the same value from every linked worktree, whose
/// own `.git` is a per-worktree administrative directory under
/// `commondir/worktrees/` — so two checkouts of one repository report one
/// repository identity, while [`RepositorySummary::path`] and
/// [`RepositorySummary::workdir`] name the checkout that was actually opened.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct RepositoryId(String);

impl RepositoryId {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The domain value this identity was created from.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same repository as another host names it: `ssh://<host>` followed by
    /// the shared Git directory there. A local identity is that directory's
    /// absolute path alone, so the two can never be equal.
    pub(crate) fn on_host(&self, host: &str) -> Self {
        Self(format!("ssh://{host}{}", self.0))
    }

    /// The host this identity names, for a repository on another host.
    ///
    /// A local identity is an absolute path and names none.
    pub fn host(&self) -> Option<&str> {
        Self::host_named(&self.0)
    }

    /// The host a saved identity names, when it is one on another host.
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

/// The comparison identity of one commit in the workspace's review model.
///
/// It is derived from the full object id, so a row's identity survives
/// reordering, paging, and re-rendering.
pub fn commit_comparison_id(oid: &str) -> ComparisonId {
    ComparisonId::new(format!("git/{oid}"))
}
