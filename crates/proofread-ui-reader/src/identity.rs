use gpui_kit::ElementId;
use proofread_comparison::FileId;

pub(crate) fn file_row(id: &FileId) -> ElementId {
    ElementId::Name(format!("proofread-file-row/{}", id.as_str()).into())
}
