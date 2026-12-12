//! One visit of a review and the next: what the window does when the reviewer
//! says where they are going.
//!
//! A caller that moves the window hands the same two questions here: detach the
//! review on screen, then attach the destination it chose. Nothing in the
//! caller keeps a list of the parts to clear or to hand the reader again, and
//! the order is not a caller's choice: the words typed in a composer reach the
//! draft first, so a write that fails leaves the reviewer exactly where they
//! were.

use super::composer::WordsNotKept;
use super::*;

impl Proofread {
    /// Take down the review on screen, keeping what the reviewer typed.
    ///
    /// A failure happens before anything else changes: the source, the
    /// selection, the pinned revisions, the persisted destination and the focus
    /// are as they were, and the editor still holds its words.
    pub(super) fn detach_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        // The words come first, and nothing else has changed yet. A navigation
        // validates them as a finding to leave with; it does not pause them the
        // way Esc and quit may.
        self.keep_composer_words_for_navigation(cx)?;
        self.leave_resume(cx);
        // The dialogs, the work in flight and the notices over the review are
        // the review's, not the destination's. The words are already kept, so
        // this does not pause them a second time.
        self.end_review_surfaces_kept(window, cx);
        // The reader forgets the review's own inputs together; its positions
        // and reading preferences are the reviewer's and stay.
        self.detail.update(cx, |detail, cx| detail.detach(cx));
        Ok(())
    }

    /// Hand the reader the inputs of the review or destination now on screen.
    ///
    /// The review state is put back to the empty one a destination with no
    /// review has, keeping only what is local to the device (the stores and the
    /// publication journal). Then only what that destination has is projected:
    /// leaving a review for the repository's own history finds no findings and
    /// no coverage, so the reader is told so once, here, rather than by a
    /// render-time repair.
    pub(super) fn attach_destination(&mut self, cx: &mut Context<Self>) {
        self.review.replace(cx);
        self.push_findings(cx);
        self.sync_coverage(cx);
    }
}
