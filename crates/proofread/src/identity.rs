//! Element identities derived from review identity.
//!
//! Repeated rows use the comparison's stable identity rather than its list
//! position, so selection and keys survive reordering and re-rendering. Review
//! group identities use the review's own identity for the same reason. The
//! helpers keep the identity format in one place for the view and its UI
//! integration tests.

use gpui_kit::ElementId;
use proofread_review::{ComparisonId, GroupId};

/// The identity of the history row for one comparison.
pub fn commit_row(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-commit-row/{}", id.as_str()).into())
}

/// The identity of one review's group in the history list.
pub fn review_group(key: &str) -> ElementId {
    ElementId::Name(format!("proofread-review-group/{key}").into())
}

/// The identity of one review's title inside its group.
pub fn review_title(key: &str) -> ElementId {
    ElementId::Name(format!("proofread-review-title/{key}").into())
}

/// The identity of one review's identity and context inside its group.
pub fn review_context(key: &str) -> ElementId {
    ElementId::Name(format!("proofread-review-context/{key}").into())
}

/// The identity of the review-outline row for one group.
///
/// The provider's group identity, never its position, so reordering the
/// outline or re-rendering it keeps selection and keyboard state on the same
/// group.
pub fn group_row(id: &GroupId) -> ElementId {
    ElementId::Name(format!("proofread-group-row/{}", id.as_str()).into())
}
