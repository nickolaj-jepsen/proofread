//! Stable review identities.
//!
//! Each identity is a newtype around its domain value, so a group, draft or
//! finding identity can never be passed where another is expected. They are
//! cheap to clone and hash, and they are what navigation and selection store
//! instead of row indexes.
//!
//! The source, review and review-key values live in `proofread-review-id`, the
//! layer the coverage record also keys on; group, draft and finding identities
//! stay here because the review model is what scopes them. Comparison
//! identities are owned by `proofread-comparison`. Both are re-exported so
//! review callers keep one import path.

use std::{fmt, sync::Arc};

/// Defines one review identity newtype over a shared domain string.
macro_rules! review_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Arc<str>);

        impl $name {
            /// Creates the identity from its stable domain value.
            pub fn new(value: impl Into<Arc<str>>) -> Self {
                Self(value.into())
            }

            /// The domain value this identity was created from.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, concat!(stringify!($name), "({:?})"), self.as_str())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self::new(value)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self::new(value)
            }
        }
    };
}

/// The review identities, owned by `proofread-review-id` and re-exported here
/// so review callers keep one import path. The coverage record names a review
/// with these same values.
pub use proofread_review_id::{ReviewId, ReviewKey, ReviewSourceId};

/// The comparison identities, owned by `proofread-comparison` and re-exported
/// here so review callers keep one import path.
pub use proofread_comparison::{ComparisonId, FileId, SnapshotId};

review_id! {
    /// One provider-supplied review group, stable across reordering.
    GroupId
}

review_id! {
    /// One reviewer's private draft of findings about one review.
    DraftId
}

review_id! {
    /// One finding inside a draft, stable across edits and removals of others.
    FindingId
}
