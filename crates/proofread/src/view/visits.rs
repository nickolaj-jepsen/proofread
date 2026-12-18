use super::composer::WordsNotKept;
use super::*;
use proofread_review_index::KnownReview;

impl Proofread {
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

    pub(super) fn detach_review_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_visit();
        self.leave_resume(cx);
        self.end_review_surfaces_kept(window, cx);
        self.detach_reader(cx);
    }

    pub(super) fn detach_review_here(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        self.keep_composer_words_for_navigation(cx)?;
        self.reset_visit(cx);
        Ok(())
    }

    fn reset_visit(&mut self, cx: &mut Context<Self>) {
        self.begin_visit();
        self.leave_resume(cx);
        self.detach_reader(cx);
        self.review.replace(cx);
        self.push_composer(cx);
    }

    pub(super) fn change_source(
        &mut self,
        source: ActiveSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), WordsNotKept> {
        self.keep_composer_words_for_navigation(cx)?;
        self.change_source_kept(source, window, cx);
        Ok(())
    }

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
        self.reset_visit(cx);
        self.enter_source(source, Some(window), cx);
    }

    /// Returns whether the branch is the review on screen. A source that is not
    /// the repository cannot show a branch comparison, so nothing is changed and
    /// the answer is `false`: a caller must not treat that as an opened review.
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
        self.keep_composer_words_for_navigation(cx)?;
        self.close_settings(window, cx);
        self.reset_visit(cx);
        self.show_branch_since(request, since, cx);
        self.review.before_branch = before;
        self.history_focus.focus(window, cx);
        Ok(true)
    }

    /// Start a new visit: every result read for the previous one is no longer
    /// this review's, even when the next visit opens the same key and pins.
    fn begin_visit(&mut self) {
        self.visit = self.visit.wrapping_add(1);
    }

    fn detach_reader(&mut self, cx: &mut Context<Self>) {
        self.detail.update(cx, |detail, cx| detail.detach(cx));
    }

    pub(super) fn attach_destination(
        &mut self,
        restore: Option<(KnownReview, Option<RepositoryLocation>)>,
        cx: &mut Context<Self>,
    ) {
        self.begin_visit();
        self.review.replace(cx);
        self.push_composer(cx);
        if let Some((known, worktree)) = restore {
            self.begin_resume(known.review.clone(), worktree, cx);
        } else {
            self.project_destination(cx);
        }
    }

    pub(super) fn project_destination(&mut self, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        self.sync_coverage(cx);
        self.sync_discussion(cx);
    }
}
