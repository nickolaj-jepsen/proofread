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
        self.detach_review_kept(window, cx);
        Ok(())
    }

    /// Take down the review on screen once its words are already with the
    /// draft.
    ///
    /// This is the second half of [`Self::detach_review`], for a navigation
    /// whose irreversible step (asking the host for a review, opening a
    /// repository) comes between keeping the words and leaving.
    pub(super) fn detach_review_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_visit();
        self.leave_resume(cx);
        // The dialogs, the work in flight and the notices over the review are
        // the review's, not the destination's. The words are already kept, so
        // this does not pause them a second time.
        self.end_review_surfaces_kept(window, cx);
        self.detach_reader(cx);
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
        self.reset_visit(cx);
        Ok(())
    }

    /// Let go of the review on screen before its destination is chosen or read.
    ///
    /// The reviewer's restore, the reader's inputs and every piece of the
    /// review's own state go together: an editor, a plugin's file filter or
    /// finding action, a Finish verdict, a description, a pending update. Only
    /// what is the device's (the stores, the publication journal and the
    /// coverage mode) is kept. Nothing here asks a plugin anything, so the
    /// destination's own offer cannot be dropped by a second reset afterwards.
    fn reset_visit(&mut self, cx: &mut Context<Self>) {
        self.begin_visit();
        self.leave_resume(cx);
        self.detach_reader(cx);
        self.review.replace(cx);
        // The editor that was open belonged to the review that was left: the
        // reader is told so here, not by a frame that notices it.
        self.push_composer(cx);
    }

    /// Show `source` as this visit's destination: the words in an open editor
    /// reach the draft first, then the review on screen lets go, and the source
    /// is entered with the destination's own (empty) review; the editor the
    /// review left does not follow it.
    ///
    /// A refusal happens before the source, the review, the selection or the
    /// reader changed: the editor keeps its words, the reason and the keyboard.
    pub(super) fn change_source(
        &mut self,
        source: ActiveSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        // The words first, and the review being restored is not the one being
        // left.
        self.keep_composer_words_for_navigation(cx)?;
        self.change_source_kept(source, window, cx);
        Ok(())
    }

    /// Show `source` as this visit's destination once its words are already
    /// with the draft.
    ///
    /// This is the second half of [`Self::change_source`], for a navigation
    /// whose irreversible step (asking the host for a review) comes between
    /// keeping the words and leaving. Keeping them again would write the same
    /// words a second time, and a failure at that point could no longer be
    /// answered: the host has already been asked.
    ///
    /// The review being left goes before the new source is entered: what
    /// entering it asks the plugins belongs to the destination, and a reset
    /// after that offer would take it away again.
    pub(super) fn change_source_kept(
        &mut self,
        source: ActiveSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_review_surfaces_kept(window, cx);
        // One owner for the reset: the review's own state goes with the review,
        // and the destination starts from the empty one. Entering the source
        // projects the destination itself, so it is not done twice here.
        self.reset_visit(cx);
        self.enter_source(source, Some(window), cx);
    }

    /// Start the branch review `request` as this visit's destination: the
    /// words in an open editor reach the draft first, then the review that was
    /// on screen goes, and the comparison is read in its place.
    ///
    /// The same two pinned revisions read in another mode, or narrowed to what
    /// is new, are the review on screen: that changes how it is read, not which
    /// review it is, so its editor stays.
    ///
    /// Returns whether the branch is the review on screen. A source that is not
    /// the repository cannot show a branch comparison, so nothing is changed and
    /// the answer is `false`: a caller must not treat that as an opened review.
    ///
    /// A refusal happens before the pins, the selection, the persisted
    /// destination or the focus changed: the editor keeps its words, the reason
    /// and the keyboard.
    pub(super) fn change_to_branch(
        &mut self,
        request: proofread_git::BranchRequest,
        since: Option<proofread_workspace_store::SavedSince>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool, WordsNotKept> {
        let same_review = self.review.branch.as_ref().is_some_and(|branch| {
            branch.request().base() == request.base() && branch.request().head() == request.head()
        });
        if same_review {
            self.show_branch_since(request, since, cx);
            return Ok(true);
        }
        // A branch review is read in the repository. Another source has no
        // comparison to show, so its reading is not taken down for one that
        // could not start.
        if self.active != Some(ActiveSource::Local) {
            return Ok(false);
        }
        // Where the title bar's way back goes is the commit the review being
        // left was opened from, not the comparison it happened to show.
        let before = self
            .review
            .before_branch
            .clone()
            .or_else(|| self.selected.clone());
        // The words are kept first, then the review that was on screen lets go
        // of everything it put there; only then is the comparison read, so the
        // reader is never handed the scope of the review being left.
        self.keep_composer_words_for_navigation(cx)?;
        self.reset_visit(cx);
        // Starting the comparison hands the reader its inputs; the visit's way
        // back is set after, and neither changes what the reader was handed.
        self.show_branch_since(request, since, cx);
        self.review.before_branch = before;
        // The command may have been activated from the keyboard, and the place
        // that had it may have been the review's own editor: the comparison is
        // now what is read, so the keyboard belongs at its list.
        self.history_focus.focus(window, cx);
        Ok(true)
    }

    /// Start a new visit: every result read for the previous one is no longer
    /// this review's, even when the next visit opens the same key and pins.
    fn begin_visit(&mut self) {
        self.visit = self.visit.wrapping_add(1);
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
        self.begin_visit();
        self.review.replace(cx);
        // No editor of the review being left is drawn in the destination.
        self.push_composer(cx);
        if let Some((known, worktree)) = restore {
            // The review is opened by the same commands a reviewer uses, at
            // the revisions it was pinned to; a retry asks for that target
            // again rather than for whatever the branch or pull request says
            // now. It projects the destination once, whether or not entering
            // its source did.
            self.begin_resume(known.review.clone(), worktree, cx);
        } else {
            self.project_destination(cx);
        }
    }

    /// Hand the reader the inputs of the review or destination now on screen.
    ///
    /// A review that is shown, one that is being brought back, and a
    /// destination with no review are three states of the same question: the
    /// findings of its draft, where they stand, its marks and its threads.
    /// Each of these operations already follows the scope of the review on
    /// screen, or of the one being restored, and does nothing when that is
    /// neither. They are cheap when nothing changed.
    pub(super) fn project_destination(&mut self, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        self.sync_discussion(cx);
    }
}
