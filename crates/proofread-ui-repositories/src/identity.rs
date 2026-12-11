//! Element identities of the history pane's rows.
//!
//! Repeated rows use the comparison's stable identity rather than its list
//! position, so selection and keys survive reordering and re-rendering. Review
//! group identities use the review's own identity for the same reason. The
//! helpers keep the identity format in one place for the pane and its UI
//! integration tests.

use gpui_kit::ElementId;
use proofread_comparison::ComparisonId;

/// The identity of the history row for one comparison.
pub fn commit_row(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-commit-row/{}", id.as_str()).into())
}

/// The identity of the history row at `index` whose commit is not read yet.
///
/// An unread row has no commit to name it by, so its place is its identity;
/// once its commit is read it becomes that commit's row.
pub fn unread_row(index: usize) -> ElementId {
    ElementId::Name(format!("proofread-commit-unread/{index}").into())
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

/// The identity of the count that stands for a row's pills past the first two
/// ("+2"), whose name lists the references it holds.
pub fn ref_overflow(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-ref-overflow/{}", id.as_str()).into())
}

/// The identity of the commit subject line inside one history row.
///
/// It exists so the shared subject spine can be measured: every row's subject
/// must start at the same offset, whichever lane its commit sits in.
pub fn row_subject(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-row-subject/{}", id.as_str()).into())
}

/// The identity of the second line of one history row: its author, age and
/// short id.
pub fn row_meta(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-row-meta/{}", id.as_str()).into())
}
