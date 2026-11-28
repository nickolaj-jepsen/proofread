//! Stable review identities.
//!
//! Each identity is a newtype around its domain value, so a comparison can
//! never be passed where a snapshot or file identity is expected. They are
//! cheap to clone and hash, and they are what navigation and selection store
//! instead of row indexes.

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

review_id! {
    /// The review a comparison belongs to, such as the built-in sample review.
    ReviewSourceId
}

review_id! {
    /// One review inside a source, such as one supplied pull request.
    ReviewId
}

/// The pair that names one review everywhere it is kept: the source that
/// supplied it and its identity inside that source.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewKey {
    source: ReviewSourceId,
    review: ReviewId,
}

impl ReviewKey {
    /// The key of `review` as supplied by `source`.
    pub fn new(source: ReviewSourceId, review: ReviewId) -> Self {
        Self { source, review }
    }

    /// The source that supplied the review.
    pub fn source(&self) -> &ReviewSourceId {
        &self.source
    }

    /// The review inside its source.
    pub fn review(&self) -> &ReviewId {
        &self.review
    }
}

review_id! {
    /// One explicit original/modified snapshot pair.
    ComparisonId
}

review_id! {
    /// One side of a comparison: what the review was compared from or to.
    SnapshotId
}

review_id! {
    /// A changed file inside a comparison, stable across reordering.
    FileId
}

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
