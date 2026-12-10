//! Stable comparison identities.
//!
//! Each identity is a newtype around its domain value, so a comparison can
//! never be passed where a snapshot or file identity is expected. They are
//! cheap to clone and hash, and they are what navigation and selection store
//! instead of row indexes.

use std::{fmt, sync::Arc};

/// Defines one comparison identity newtype over a shared domain string.
macro_rules! comparison_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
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

comparison_id! {
    /// One explicit original/modified snapshot pair.
    ComparisonId
}

comparison_id! {
    /// One side of a comparison: what the review was compared from or to.
    SnapshotId
}

comparison_id! {
    /// A changed file inside a comparison, stable across reordering.
    FileId
}
