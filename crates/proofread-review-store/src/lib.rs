//! What this device keeps per review: one file per review in a directory the
//! caller names: the private drafts, the reviewer's marks and what was sent to a
//! forge kept there.
//!
//! Nothing here resolves where the application keeps its state: composition
//! computes the directory (beside the workspace file) and hands it down, so
//! this crate needs neither the workspace document nor the window.

/// The longest identity, path, address, revision or message kept for one field
/// of a draft, a mark or a publication record.
pub(crate) const MAX_FIELD: usize = 4096;

mod coverage;
mod drafts;
mod publications;

pub use coverage::CoverageStore;
pub use publications::{
    By, Loaded, Place, PublicationStore, PublishedCopy, State, SubmissionAttempt,
};

pub use drafts::{DraftStore, MAX_REPLY_CHARS, ReplyAttempt, SavedReplies};
