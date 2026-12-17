pub mod finding_card;
pub mod per_file;
pub mod words;

gpui_kit::actions!(proofread, [EditFinding,]);

#[cfg(test)]
mod tests {
    use gpui_kit::Action as _;

    use super::EditFinding;

    #[test]
    fn the_edit_action_keeps_the_window_namespace() {
        assert_eq!(EditFinding.name(), "proofread::EditFinding");
    }
}
