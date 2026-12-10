//! A finding as the reviewer reads it in the diff.
//!
//! [`finding_card`] draws one finding's card, under its line, under its file's
//! header or pinned above the first file, and reports what the reviewer asked
//! for through [`finding_card::CardHandlers`]; [`words`] says where a finding
//! is, what an update did to it and what it was written on, in the same words
//! the card, the draft list and the composer use; [`per_file`] says which
//! findings are about one file, for its row. They take the finding, where
//! each one stands and the actions plugins offer as inputs; the draft, its
//! store and what each request does stay with the window.
//!
//! The card's Edit control names its action, so [`EditFinding`] is declared
//! here, beside the card that shows its key; the window binds its keys.

pub mod finding_card;
pub mod per_file;
pub mod words;

gpui_kit::actions!(
    proofread,
    [
        /// Edit the finding under the selected line.
        EditFinding,
    ]
);

#[cfg(test)]
mod tests {
    use gpui_kit::Action as _;

    use super::EditFinding;

    /// The action keeps the window's namespace, so a keymap or a command that
    /// names it by `proofread::…` still finds it.
    #[test]
    fn the_edit_action_keeps_the_window_namespace() {
        assert_eq!(EditFinding.name(), "proofread::EditFinding");
    }
}
