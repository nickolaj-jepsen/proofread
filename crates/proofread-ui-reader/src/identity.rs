//! Element identities of the reader's own rows.

use gpui_kit::ElementId;
use proofread_comparison::FileId;

/// The identity of the file-list row for one changed file.
///
/// The file's own identity, never its position, so the row keeps its selection
/// and keyboard state when the list is re-read.
pub(crate) fn file_row(id: &FileId) -> ElementId {
    ElementId::Name(format!("proofread-file-row/{}", id.as_str()).into())
}
