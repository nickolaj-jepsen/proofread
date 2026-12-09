//! Element identities derived from review identity.
//!
//! Repeated rows use the comparison's stable identity rather than its list
//! position, so selection and keys survive reordering and re-rendering. Review
//! group identities use the review's own identity for the same reason. The
//! helpers keep the identity format in one place for the view and its UI
//! integration tests.

use gpui_kit::ElementId;
use proofread_review::{ComparisonId, FileId, GroupId};

// The history pane's identities are its own. This re-export is temporary, so
// the integration tests keep compiling while they still name the ids through
// this module; it goes once those tests name the history pane's crate.
pub use proofread_ui_repositories::identity::{
    commit_row, graph_cell, ref_chip, review_context, review_group, review_title, row_meta,
    row_subject,
};

/// The identity of the file-list row for one changed file.
///
/// The file's own identity, never its position, so the row keeps its selection
/// and keyboard state when the list is re-read.
pub fn file_row(id: &FileId) -> ElementId {
    ElementId::Name(format!("proofread-file-row/{}", id.as_str()).into())
}

/// The identity of the parent-choice control for one commit's parent.
///
/// The parent's own commit identity names the control, so a merge's choices
/// keep their identity and selection state whatever order they are drawn in.
pub fn parent_choice(commit: &ComparisonId, parent_oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-parent-choice/{}/{}", commit.as_str(), parent_oid).into())
}

/// The identity of the review-outline row for one group.
///
/// The provider's group identity, never its position, so reordering the
/// outline or re-rendering it keeps selection and keyboard state on the same
/// group.
pub fn group_row(id: &GroupId) -> ElementId {
    ElementId::Name(format!("proofread-group-row/{}", id.as_str()).into())
}

/// The identity of one row of the followed file's history.
///
/// The commit names the row, so re-reading the scope, reordering it, or
/// re-rendering it keeps the row attached to the commit it describes.
pub fn follow_row(oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-follow-row/{oid}").into())
}

/// The identity of the subject line inside one followed-file row.
///
/// It exists for the same reason the history row's subject does: the line is
/// measured on its own, and it must be measured for the commit it describes.
pub fn follow_subject(oid: &str) -> ElementId {
    ElementId::Name(format!("proofread-follow-subject/{oid}").into())
}
