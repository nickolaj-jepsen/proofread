//! What this device keeps per review: one file per review in a directory the
//! caller names, and the private drafts kept there.
//!
//! Nothing here resolves where the application keeps its state: composition
//! computes the directory (beside the workspace file) and hands it down, so
//! this crate needs neither the workspace document nor the window.

mod drafts;
mod review_files;

pub use drafts::{DraftStore, MAX_REPLY_CHARS, ReplyAttempt, SavedReplies};
pub use review_files::ReviewFiles;
