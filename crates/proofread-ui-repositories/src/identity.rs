use gpui_kit::ElementId;
use proofread_comparison::ComparisonId;

pub fn commit_row(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-commit-row/{}", id.as_str()).into())
}

pub fn unread_row(index: usize) -> ElementId {
    ElementId::Name(format!("proofread-commit-unread/{index}").into())
}

pub fn review_group(key: &str) -> ElementId {
    ElementId::Name(format!("proofread-review-group/{key}").into())
}

pub fn review_title(key: &str) -> ElementId {
    ElementId::Name(format!("proofread-review-title/{key}").into())
}

pub fn review_context(key: &str) -> ElementId {
    ElementId::Name(format!("proofread-review-context/{key}").into())
}

pub fn graph_cell(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-graph-cell/{}", id.as_str()).into())
}

/// The key is the reference's full name — `refs/heads/main`,
/// `refs/remotes/origin/release` — because that is the reference's identity.
pub fn ref_chip(id: &ComparisonId, ref_name: &str) -> ElementId {
    ElementId::Name(format!("proofread-ref-label/{}/{}", id.as_str(), ref_name).into())
}

pub fn ref_overflow(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-ref-overflow/{}", id.as_str()).into())
}

pub fn row_subject(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-row-subject/{}", id.as_str()).into())
}

pub fn row_meta(id: &ComparisonId) -> ElementId {
    ElementId::Name(format!("proofread-row-meta/{}", id.as_str()).into())
}
