//! The review reader, below the window that composes it: the detail pane's
//! entity, with its diff, file list, marks and composer.
//!
//! [`detail`] holds [`detail::ReviewDetail`], the entity that draws one
//! comparison's changes with the findings, threads and composer placed in
//! them. The window creates it, pushes it inputs and applies what it asks for
//! ([`detail::DetailAsk`], which carries the review whose drawing asked, and the
//! plugin intents); it holds neither the window nor the extension host.
//!
//! [`presentation`] prepares a comparison for display away from the UI thread;
//! [`lines`] keeps a patch's lines in the order the diff draws them and moves
//! the selected line through them; [`scroll`] knows the reading position and
//! what the diff's scroll shows, from sentinels painted with the diff. They
//! take the comparison, the tools and the diff's state as inputs.
//!
//! The data the pane takes also lives here: [`files`] is the changed-file list
//! (each file's change in words, and its row), [`coverage`] what the workspace
//! knows of coverage, [`pick`] the line the reviewer picked and [`chosen`] how
//! the chosen option of a switch reads. [`composer`] draws the composer, the
//! editor placed in the diff where a finding is written, from a snapshot the
//! window owns, and reports what the reviewer asked for through handlers.
//!
//! The pane's controls name their actions and the key context they are bound
//! in, so the file and change navigation actions, [`DETAIL_KEY_CONTEXT`] and
//! [`WORKSPACE_KEY_CONTEXT`] are declared here; the window binds their keys.

pub mod chosen;
pub mod composer;
pub mod coverage;
pub mod detail;
pub mod files;
mod identity;
pub mod lines;
pub mod pick;
pub mod presentation;
pub mod scroll;

gpui_kit::actions!(
    proofread,
    [
        /// Reveal the previous file of the displayed comparison.
        ShowPreviousFile,
        /// Reveal the next file of the displayed comparison.
        ShowNextFile,
        /// Choose a changed file of the displayed comparison by name.
        GoToFile,
        /// Switch the diff between every file in one scroll and one file at a
        /// time.
        SwitchFilesView,
        /// Switch the diff between unified and split.
        SwitchDiffLayout,
        /// Reveal the previous changed group of the displayed comparison.
        ShowPreviousChange,
        /// Reveal the next changed group of the displayed comparison.
        ShowNextChange,
    ]
);

/// The key context in which file and change navigation is bound.
pub const DETAIL_KEY_CONTEXT: &str = "ProofreadDetail";

/// The key context the whole workspace dispatches in.
///
/// Commands that are not owned by one pane — opening a repository, extending
/// the history — are bound here, so they work from wherever focus sits inside
/// the window.
pub const WORKSPACE_KEY_CONTEXT: &str = "ProofreadWorkspace";

#[cfg(test)]
mod tests {
    use gpui_kit::Action as _;

    use super::*;

    /// The actions keep the window's namespace, so a keymap or a command that
    /// names them by `proofread::…` still finds them.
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
    fn the_previous_change_action_keeps_the_window_namespace() {
        assert_eq!(ShowPreviousChange.name(), "proofread::ShowPreviousChange");
    }

    #[test]
    fn the_next_change_action_keeps_the_window_namespace() {
        assert_eq!(ShowNextChange.name(), "proofread::ShowNextChange");
    }

    /// The key contexts keep their names, so the window's bindings and every
    /// tooltip that looks a key up in them still match.
    #[test]
    fn the_detail_key_context_keeps_its_name() {
        assert_eq!(DETAIL_KEY_CONTEXT, "ProofreadDetail");
    }

    #[test]
    fn the_workspace_key_context_keeps_its_name() {
        assert_eq!(WORKSPACE_KEY_CONTEXT, "ProofreadWorkspace");
    }
}
