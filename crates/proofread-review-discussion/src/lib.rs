//! The discussion a forge holds on a review: shared threads, where each sits
//! on a comparison, and the conversation around them.
//!
//! This is shared feedback, kept apart from the reviewer's private draft. The
//! crate holds data and its limits only, over `proofread-comparison` and
//! `proofread-review-id`, so a card that draws a thread need not link the
//! review model.

mod revision;
mod thread;

pub use revision::short_revision;

pub use thread::{
    ConversationItem, ConversationKind, LineAnchor, MAX_CONVERSATION, MAX_THREAD_COMMENTS,
    MAX_THREADS, Placement, SharedThread, ThreadComment, ThreadId, ThreadLocation, ThreadSet,
    Truncation,
};
