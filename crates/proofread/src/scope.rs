//! The review a draft and its coverage belong to: a leaf both read.

use proofread_review::ReviewKey;

/// The review a draft belongs to, and the revisions it was pinned to.
///
/// It is derived from what the workspace shows and is the draft's key: a
/// different review is a different draft, and a review that moves to newer
/// revisions keeps its draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReviewScope {
    pub(crate) key: ReviewKey,
    pub(crate) base_revision: String,
    pub(crate) head_revision: String,
}

impl ReviewScope {
    pub(crate) fn same_review(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
