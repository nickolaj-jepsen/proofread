pub mod answer;
mod changed_words;
pub mod chosen;
pub mod code_card;
pub mod composer;
pub mod coverage;
pub mod detail;
pub mod files;
mod identity;
pub mod lines;
mod name_choice;
pub mod names;
pub mod pick;
pub mod picture;
pub mod presentation;
mod scope;
pub mod scroll;
pub mod source_page;
mod syntax;

pub use syntax::code_styles;

gpui_kit::actions!(
    proofread,
    [
        ShowPreviousFile,
        ShowNextFile,
        GoToFile,
        SwitchFilesView,
        SwitchDiffLayout,
        SwitchWhitespace,
        ShowPreviousChange,
        ShowNextChange,
        ShowDefinition,
        ShowUses,
        PreviousName,
        NextName,
        ChooseName,
        LeaveNames,
        CloseCodeCard,
    ]
);

pub const DETAIL_KEY_CONTEXT: &str = "ProofreadDetail";

/// While a name of the selected line is being chosen with the keyboard.
pub const NAMES_KEY_CONTEXT: &str = "ProofreadNames";

pub const CODE_CARD_KEY_CONTEXT: &str = "ProofreadCodeCard";

pub const WORKSPACE_KEY_CONTEXT: &str = "ProofreadWorkspace";

#[cfg(test)]
mod tests {
    use gpui_kit::Action as _;

    use super::*;

    #[test]
    fn the_previous_file_action_keeps_the_window_namespace() {
        assert_eq!(ShowPreviousFile.name(), "proofread::ShowPreviousFile");
    }

    #[test]
    fn the_next_file_action_keeps_the_window_namespace() {
        assert_eq!(ShowNextFile.name(), "proofread::ShowNextFile");
    }

    #[test]
    fn the_go_to_file_action_keeps_the_window_namespace() {
        assert_eq!(GoToFile.name(), "proofread::GoToFile");
    }

    #[test]
    fn the_files_view_action_keeps_the_window_namespace() {
        assert_eq!(SwitchFilesView.name(), "proofread::SwitchFilesView");
    }

    #[test]
    fn the_diff_layout_action_keeps_the_window_namespace() {
        assert_eq!(SwitchDiffLayout.name(), "proofread::SwitchDiffLayout");
    }

    #[test]
    fn the_whitespace_action_keeps_the_window_namespace() {
        assert_eq!(SwitchWhitespace.name(), "proofread::SwitchWhitespace");
    }

    #[test]
    fn the_previous_change_action_keeps_the_window_namespace() {
        assert_eq!(ShowPreviousChange.name(), "proofread::ShowPreviousChange");
    }

    #[test]
    fn the_next_change_action_keeps_the_window_namespace() {
        assert_eq!(ShowNextChange.name(), "proofread::ShowNextChange");
    }

    #[test]
    fn the_detail_key_context_keeps_its_name() {
        assert_eq!(DETAIL_KEY_CONTEXT, "ProofreadDetail");
    }

    #[test]
    fn the_workspace_key_context_keeps_its_name() {
        assert_eq!(WORKSPACE_KEY_CONTEXT, "ProofreadWorkspace");
    }

    #[test]
    fn the_actions_about_names_keep_the_window_namespace() {
        for (name, expected) in [
            (ShowDefinition.name(), "proofread::ShowDefinition"),
            (ShowUses.name(), "proofread::ShowUses"),
            (PreviousName.name(), "proofread::PreviousName"),
            (NextName.name(), "proofread::NextName"),
            (ChooseName.name(), "proofread::ChooseName"),
            (LeaveNames.name(), "proofread::LeaveNames"),
            (CloseCodeCard.name(), "proofread::CloseCodeCard"),
        ] {
            assert_eq!(name, expected);
        }
    }

    #[test]
    fn the_key_contexts_of_names_keep_the_words_keys_are_bound_with() {
        assert_eq!(NAMES_KEY_CONTEXT, "ProofreadNames");
        assert_eq!(CODE_CARD_KEY_CONTEXT, "ProofreadCodeCard");
    }
}
