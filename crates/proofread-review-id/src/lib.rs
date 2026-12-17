mod source;

pub use source::{ReviewSource, SourceProvenance};

use std::{fmt, sync::Arc};

macro_rules! review_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Arc<str>);

        impl $name {
            pub fn new(value: impl Into<Arc<str>>) -> Self {
                Self(value.into())
            }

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
    ReviewSourceId
}

review_id! {
    ReviewId
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewKey {
    source: ReviewSourceId,
    review: ReviewId,
}

impl ReviewKey {
    pub fn new(source: ReviewSourceId, review: ReviewId) -> Self {
        Self { source, review }
    }

    pub fn source(&self) -> &ReviewSourceId {
        &self.source
    }

    pub fn review(&self) -> &ReviewId {
        &self.review
    }
}

/// The revisions are not part of the key: a review that moves to newer
/// revisions keeps its draft.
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
