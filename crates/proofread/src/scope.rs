use proofread_review::ReviewKey;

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
