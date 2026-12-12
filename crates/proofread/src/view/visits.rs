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
use proofread_review_index::KnownReview;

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
        self.detach_reader(cx);
        Ok(())
    }

    /// Take down a review being left for another placement in the same window,
    /// keeping what the reviewer typed.
    ///
    /// This is the same step as [`Self::detach_review`] for a navigation that
    /// has no review dialogs to close from where it runs: a commit or a
    /// reference chosen in the repository the review is read in. The words are
    /// validated first and the reader lets the review's own inputs go, so the
    /// next comparison cannot inherit a finding, a mark or a composer. The
    /// review's own state is put back to the empty one a destination has, so
    /// nothing of it (an editor, a dialog's state, a pending update) can block
    /// the next visit.
    pub(super) fn detach_review_here(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        self.keep_composer_words_for_navigation(cx)?;
        self.leave_resume(cx);
        self.detach_reader(cx);
        self.review.replace(cx);
        Ok(())
    }

    /// Hand the reader nothing of the review it was showing: its findings,
    /// threads, composer, marks and notes go together, while its positions and
    /// reading preferences stay the reviewer's.
    fn detach_reader(&mut self, cx: &mut Context<Self>) {
        self.detail.update(cx, |detail, cx| detail.detach(cx));
    }

    /// Start one visit: the review on screen for `restore` when one is being
    /// brought back, else nothing, and the reader's inputs for it.
    ///
    /// The review state is put back to the empty one a destination has, keeping
    /// only what is local to the device (the stores and the publication
    /// journal). Then one projection hands the reader exactly what the
    /// destination has: a review being brought back keeps its own draft, its
    /// reason and its retry, while a destination with no review has no
    /// findings, marks or threads. Nothing here is left for a render-time
    /// repair to notice.
    pub(super) fn attach_destination(
        &mut self,
        restore: Option<(KnownReview, Option<RepositoryLocation>)>,
        cx: &mut Context<Self>,
    ) {
        self.review.replace(cx);
        if let Some((known, worktree)) = restore {
            // The review is opened by the same commands a reviewer uses, at
            // the revisions it was pinned to; a retry asks for that target
            // again rather than for whatever the branch or pull request says
            // now.
            self.begin_resume(known.review.clone(), worktree, cx);
        }
        self.project_destination(cx);
    }

    /// Hand the reader the inputs of the review or destination now on screen.
    ///
    /// A review that is shown, one that is being brought back, and a
    /// destination with no review are three states of the same question: the
    /// findings of its draft, where they stand, its marks and its threads.
    /// Each of these operations already follows the scope of the review on
    /// screen, or of the one being restored, and does nothing when that is
    /// neither. They are cheap when nothing changed.
    fn project_destination(&mut self, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        self.sync_discussion(cx);
    }
}
