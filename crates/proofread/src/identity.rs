//! Element identities derived from review identity.
//!
//! Repeated rows use the comparison's stable identity rather than its list
//! position, so selection and keys survive reordering and re-rendering. The
//! helpers keep the identity format in one place for the view and its UI
//! integration tests.

use gpui_kit::ElementId;
use proofread_review::ComparisonId;

/// The identity of the history row for one comparison.
pub fn commit_row(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-commit-row/{}", id.as_str()).into())
}
