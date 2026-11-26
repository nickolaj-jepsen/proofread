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

/// The identity of the parent-choice control for one commit's parent.
///
/// The parent's own commit identity names the control, so a merge's choices
/// keep their identity and selection state whatever order they are drawn in.
pub fn parent_choice(commit: &ComparisonId, parent_oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-parent-choice/{}/{}", commit.as_str(), parent_oid).into())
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

/// The identity of the graph cell drawn inside one commit's row.
///
/// The cell belongs to the commit, not to a row number: paging, ref changes,
/// and re-rendering all keep the graph attached to the same commit.
pub fn graph_cell(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-graph-cell/{}", id.as_str()).into())
}

/// The identity of one reference label in a commit's row.
///
/// The key is the reference's full name — `refs/heads/main`,
/// `refs/remotes/origin/release` — because that is the reference's identity;
/// the shortened name is presentation only, so retitling it cannot redirect the
/// element to another reference.
pub fn ref_chip(id: &ComparisonId, ref_name: &str) -> ElementId {
    ElementId::Name(format!("proofread-ref-label/{}/{}", id.as_str(), ref_name).into())
}

/// The identity of the commit subject line inside one history row.
///
/// It exists so the shared subject spine can be measured: every row's subject
/// must start at the same offset, whichever lane its commit sits in.
pub fn row_subject(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-row-subject/{}", id.as_str()).into())
}
