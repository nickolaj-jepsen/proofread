//! Stable review identities.
//!
//! A [`ReviewSourceId`] names where a review came from and a [`ReviewId`] names
//! one review inside that source; together they are the [`ReviewKey`] one
//! review is kept and looked up under. They live below the review model so that
//! every owner keyed by review - the review model itself and the coverage
//! record - names a review with the same value, never a translated copy.
//!
//! Each identity is a newtype around its domain value, so a source can never be
//! passed where a review is expected. They are cheap to clone and hash, and
//! they are what navigation and storage key on instead of row indexes.
//!
//! A [`ReviewSource`] pairs a source's identity with its title and its
//! [`SourceProvenance`], the honest statement of whether its data is sample,
//! extension-supplied or read from a repository.
//!
//! Comparison-scoped identities (`ComparisonId` and friends) are owned by
//! `proofread-comparison`; group, draft and finding identities stay with the
//! review model that scopes them.

mod source;

pub use source::{ReviewSource, SourceProvenance};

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

/// The key a local branch comparison keeps its draft and marks under: the
/// repository's own source, and a review named by the two branch names the
/// reviewer chose.
///
/// The revisions are not part of the key: a review that moves to newer
/// revisions keeps its draft. Two repositories with the same branch names have
/// different sources, and two comparisons in one repository have different
/// reviews.
#[must_use]
pub fn branch_draft_key(repository: &str, base_name: &str, head_name: &str) -> ReviewKey {
    ReviewKey::new(
        ReviewSourceId::new(format!("git/{repository}")),
        ReviewId::new(format!("git/branch/{base_name}..{head_name}")),
    )
}

#[cfg(test)]
mod tests {
    use super::{ReviewId, ReviewKey, ReviewSourceId};

    #[test]
    fn a_key_is_its_source_plus_review() {
        let key = ReviewKey::new(ReviewSourceId::new("git/repo"), ReviewId::new("main..two"));
        assert_eq!(key.source().as_str(), "git/repo");
        assert_eq!(key.review().as_str(), "main..two");
        assert_eq!(
            key,
            ReviewKey::new(
                ReviewSourceId::from("git/repo"),
                ReviewId::from("main..two")
            )
        );
        assert_eq!(
            format!("{key:?}"),
            "ReviewKey { source: ReviewSourceId(\"git/repo\"), review: ReviewId(\"main..two\") }"
        );
    }
}
