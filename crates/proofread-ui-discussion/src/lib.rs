pub mod discussion;
pub mod thread_card;

gpui_kit::actions!(proofread, [PostReply, BackToReply,]);

pub const REPLY_CONFIRM_KEY_CONTEXT: &str = "ProofreadReplyConfirm";

#[cfg(test)]
mod tests {
    use gpui_kit::Action as _;

    use super::{BackToReply, PostReply};

    #[test]
    fn the_reply_actions_keep_the_window_namespace() {
        assert_eq!(PostReply.name(), "proofread::PostReply");
        assert_eq!(BackToReply.name(), "proofread::BackToReply");
    }
}
