//! A pull request's forge threads as the reviewer reads and answers them.
//!
//! [`discussion`] holds the words a thread is told in and draws one comment of
//! a conversation; [`thread_card`] draws a thread as a card, in the diff or in
//! the Threads tab, with the reply field that opens under it. They take narrow
//! inputs — a snapshot of the thread as shown, the reply on screen and the
//! moment ages are read against — and report what the reviewer asked for
//! through [`thread_card::Handlers`]. The window owns the replies, their
//! records and what posting one does.
//!
//! The reply's confirmation is a key context of its own, so its two actions
//! are declared here, beside the card that handles them; the window binds
//! their keys.

pub mod discussion;
pub mod thread_card;

gpui_kit::actions!(
    proofread,
    [
        /// Post the reply the confirmation shows, once.
        PostReply,
        /// Go from the reply's confirmation back to the field, keeping the text.
        BackToReply,
    ]
);

/// The key context of a reply's confirmation, in which [`PostReply`] and
/// [`BackToReply`] are bound.
pub const REPLY_CONFIRM_KEY_CONTEXT: &str = "ProofreadReplyConfirm";

#[cfg(test)]
mod tests {
    use gpui_kit::Action as _;

    use super::{BackToReply, PostReply};

    /// The actions keep the window's namespace, so a keymap or a command that
    /// names them by `proofread::…` still finds them.
    #[test]
    fn the_reply_actions_keep_the_window_namespace() {
        assert_eq!(PostReply.name(), "proofread::PostReply");
        assert_eq!(BackToReply.name(), "proofread::BackToReply");
    }
}
