use gpui_kit::ElementId;
use proofread_review::{ComparisonId, GroupId};

pub fn parent_choice(commit: &ComparisonId, parent_oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-parent-choice/{}/{}", commit.as_str(), parent_oid).into())
}

pub fn group_row(id: &GroupId) -> ElementId {
    ElementId::Name(format!("proofread-group-row/{}", id.as_str()).into())
}

pub fn follow_row(oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-follow-row/{oid}").into())
}

pub fn search_row(oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-search-row/{oid}").into())
}

pub fn search_subject(oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-search-subject/{oid}").into())
}

pub fn follow_subject(oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-follow-subject/{oid}").into())
}
