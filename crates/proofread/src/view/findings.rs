use proofread_review::{Comparison, ComparisonContext, Finding, FindingId, ReviewKey, seen_in};
use proofread_review_id::branch_draft_key;

use super::*;
use crate::scope::ReviewScope;
use proofread_ui_reader::composer::Scope;
use proofread_ui_reader::detail::{DetailAsk, DetailEvent};
use proofread_ui_reader::pick::LinePick;

impl Proofread {
    pub(super) fn review_scope(&self, cx: &App) -> Option<ReviewScope> {
        self.shown_scope(cx).or_else(|| self.resume_scope())
    }

    pub(super) fn shown_scope(&self, cx: &App) -> Option<ReviewScope> {
        if let Some(branch) = &self.review.branch {
            branch.ready_comparison()?;
            let request = branch.request();
            let repository = self.local.read(cx).summary()?.id().as_str().to_owned();
            let key = branch_draft_key(&repository, request.base().name(), request.head().name());
            return Some(ReviewScope {
                key,
                base_revision: request.base().id().to_owned(),
                head_revision: request.head().id().to_owned(),
            });
        }
        if !matches!(self.active, Some(ActiveSource::Forge { .. })) || !self.files_navigator(cx) {
            return None;
        }
        let reviews = self.extensions.read(cx).forge_reviews()?;
        let review = reviews.reviews().first()?;
        let revision = |role: &str| {
            review
                .metadata()
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().id().to_owned())
        };
        Some(ReviewScope {
            key: ReviewKey::new(
                reviews.source().id().clone(),
                review.metadata().id().clone(),
            ),
            base_revision: revision("Base")?,
            head_revision: revision("Head")?,
        })
    }

    pub(super) fn sync_findings(&mut self, cx: &mut Context<Self>) {
        let scope = self.review_scope(cx);
        if self.review.findings.follow(scope) {
            self.review.analyzers.clear_status();
            self.review.runs.reset();
            self.review.file_filter.note = None;
            self.push_composer(cx);
        }
        self.push_findings(cx);
    }

    pub(super) fn push_findings(&mut self, cx: &mut Context<Self>) {
        if let Some(branch) = &self.review.branch
            && let Some((part, whole)) = branch.part_and_whole()
        {
            let whole = whole.comparison();
            let request = branch.request();
            let against = ComparisonContext::new(whole, request.base().id(), request.head().id());
            self.review
                .findings
                .carry_out_of(part.comparison(), whole, &against);
        }
        let shown = self.review.findings.draft().map(|draft| {
            draft
                .findings()
                .iter()
                .filter_map(|finding| self.on_screen(finding))
                .collect::<Vec<_>>()
        });
        let stands = self.review.findings.stands(self.reviewing_uncommitted());
        let owner = self.review.findings.key().cloned();
        self.detail.update(cx, |detail, cx| {
            detail.set_owner(owner);
            detail.set_findings(shown, cx);
            detail.set_stands(stands, cx);
        });
        self.sync_finding_actions(cx);
        self.push_waiting(cx);
        self.keep_review_record(cx);
        cx.notify();
    }

    /// `finding` where it stands on the comparison shown, if that is there.
    pub(super) fn on_screen(&self, finding: &Finding) -> Option<Finding> {
        match self
            .review
            .branch
            .as_ref()
            .and_then(|branch| branch.part_and_whole())
        {
            Some((part, whole)) => seen_in(finding, whole.comparison(), part.comparison()),
            None => Some(finding.clone()),
        }
    }

    pub(super) fn findings_are_stale(&self, cx: &App) -> bool {
        self.review.findings.scope() != self.review_scope(cx).as_ref()
    }

    /// A control drawn for one review can be clicked after another has been
    /// opened: the region hands the ask back in the name of the review whose
    /// drawing made it, and draft-local names (`finding-1`, a path, a thread
    /// id) collide between reviews. Only the review it was drawn for answers it.
    pub(super) fn owns_draft(&self, owner: Option<&ReviewKey>) -> bool {
        self.review.findings.key() == owner
    }

    pub(super) fn on_detail_event(
        &mut self,
        ask: &DetailAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ask.event.names_a_draft_target() && !self.owns_draft(ask.review.as_ref()) {
            return;
        }
        let event = &ask.event;
        match event {
            DetailEvent::WriteOnLine(pick) => self.write_on_line(pick.clone(), window, cx),
            DetailEvent::WriteOnFile => self.write_on_file(window, cx),
            DetailEvent::WriteOnComparison => self.write_on_comparison(window, cx),
            DetailEvent::Edit(id) => self.edit_finding(id, window, cx),
            DetailEvent::ComposerScope(scope) => self.switch_composer_scope(*scope, window, cx),
            DetailEvent::ComposerSave => self.save_composer(window, cx),
            DetailEvent::ComposerSuggest => self.suggest_change(window, cx),
            DetailEvent::ComposerDiscard => self.discard_composer(window, cx),
            DetailEvent::ComposerClose => {
                let _ = self.close_composer(window, cx);
            }
            DetailEvent::Remove(id) => self.remove_finding(id, cx),
            DetailEvent::RunAction(id, key) => self.run_finding_action(id, key, cx),
            DetailEvent::PlaceUnmatched(id) => self.place_unmatched(id, cx),
            DetailEvent::KeepUnmatched(id) => self.keep_unmatched(id, cx),
            DetailEvent::ReplyTo(_)
            | DetailEvent::SelectThread(_)
            | DetailEvent::SettleReply(..)
            | DetailEvent::AskedOfThread(..)
            | DetailEvent::ReplyReview
            | DetailEvent::ReplyPost
            | DetailEvent::ReplyBack
            | DetailEvent::ReplyClose
            | DetailEvent::ReplyConnect(_) => {
                self.on_thread_event(event, window, cx);
            }
            DetailEvent::ReadingChoicesChanged => self.persist_workspace(cx),
            DetailEvent::ChooseReviewed { path, reviewed } => {
                self.detail
                    .update(cx, |detail, cx| detail.choose_for_command(path, cx));
                if *reviewed {
                    self.mark_reviewed_and_next(cx);
                } else {
                    self.unmark_reviewed(cx);
                }
            }
            DetailEvent::AllowAnalyzers(file) => self.allow_analyzers(file, cx),
            DetailEvent::RetryRead(_) => self.retry_remote_sides(cx),
            DetailEvent::Compare(mode) => self.set_branch_mode(*mode, cx),
            DetailEvent::OpenInEditor => self.open_in_editor(window, cx),
            DetailEvent::FollowFile(path) => self.follow_file(path.as_deref(), window, cx),
            DetailEvent::ReturnToReview => self.return_to_review(cx),
            DetailEvent::LeftAfterItsEnd {
                review,
                file,
                change,
            } => self.mark_left_file(review, file, change.clone(), cx),
            DetailEvent::Name(ask) => self.on_name(ask, false, window, cx),
        }
    }

    pub(super) fn writing_context(&mut self, cx: &mut Context<Self>) -> Option<ComparisonContext> {
        self.sync_findings(cx);
        // The draft is followed for a review being brought back as well as for
        // one that is shown, so the open draft is not enough: only a comparison
        // that is the review's own is a place its findings can be written on.
        let Some(scope) = self.shown_scope(cx) else {
            if self.is_resuming() {
                self.review.findings.say(
                    "This review is not shown yet, so a new finding cannot be written against \
                     it. Your saved findings are kept.",
                );
                cx.notify();
                return None;
            }
            if self.reading_a_commit() {
                return None;
            }
            self.review.findings.say(
                "Findings are written in a branch review or a pull request. \
                 Open one first.",
            );
            cx.notify();
            return None;
        };
        let comparison = self.detail.read(cx).comparison().cloned();
        let Some(comparison) = comparison else {
            if self.is_resuming() {
                self.review.findings.say(
                    "This review is not shown yet, so a new finding cannot be written against \
                     it. Your saved findings are kept.",
                );
                cx.notify();
                return None;
            }
            self.review
                .findings
                .say("The comparison is still being prepared. Write the finding once it is shown.");
            cx.notify();
            return None;
        };
        Some(self.context_on(&comparison, &scope))
    }

    pub(super) fn write_on_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose(Scope::Change, None, window, cx);
    }

    pub(super) fn write_on_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose(Scope::File, None, window, cx);
    }

    pub(super) fn write_on_line(
        &mut self,
        pick: Option<LinePick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.compose(Scope::Line, pick, window, cx);
    }

    pub(super) fn place_unmatched(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if self
            .review
            .branch
            .as_ref()
            .is_some_and(|branch| branch.commits().is_some())
        {
            self.review.findings.say(
                "A finding is placed on a line of the whole review. Choose All changes first.",
            );
            cx.notify();
            return;
        }
        let Some(against) = self.current_context(cx) else {
            return;
        };
        let pick = self.detail.read(cx).selected_line(cx);
        let Some(pick) = pick else {
            self.review.findings.say(
                "Select the line first: click its line number in the diff, then choose Place on                  selected line again.",
            );
            cx.notify();
            return;
        };
        let target = {
            let detail = self.detail.read(cx);
            detail
                .file_at_path(&pick.path)
                .zip(detail.comparison().cloned())
        };
        let Some((file, comparison)) = target else {
            self.review
                .findings
                .say("That line is not in a file of this review.");
            cx.notify();
            return;
        };
        if let Some(words) = super::composer::too_many_lines(&pick) {
            self.review.findings.say(words);
            cx.notify();
            return;
        }
        match self.review.findings.place_on_lines(
            id,
            &comparison,
            &against,
            &file,
            pick.side,
            pick.first..=pick.line,
        ) {
            Ok(()) => {
                if self.review.findings.notice().is_none() {
                    self.review.findings.say(format!(
                        "The finding is now on {} of {}. What it was written on is kept with it.",
                        pick.words(),
                        pick.path
                    ));
                }
            }
            Err(_) => self.review.findings.say(
                "That line has no text to place a finding on, or the finding is not waiting for \
                 a place. Choose another line.",
            ),
        }
        self.push_findings(cx);
    }

    pub(super) fn keep_unmatched(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if self.review.findings.keep_unmatched(id).is_ok()
            && self.review.findings.notice().is_none()
        {
            self.review
                .findings
                .say("The finding is kept as it is, not placed on any line.");
        }
        self.push_findings(cx);
    }

    pub(super) fn current_context(&self, cx: &App) -> Option<ComparisonContext> {
        let scope = self.shown_scope(cx)?;
        let comparison = self.detail.read(cx).comparison()?;
        Some(self.context_on(comparison, &scope))
    }

    /// What a finding written now is written against: the review's revisions,
    /// or those of the commits it is narrowed to.
    pub(super) fn context_on(
        &self,
        comparison: &Comparison,
        scope: &ReviewScope,
    ) -> ComparisonContext {
        let commits = self
            .review
            .branch
            .as_ref()
            .and_then(|branch| branch.commits());
        match commits {
            Some(commits) => ComparisonContext::new(comparison, &commits.base, &commits.newest),
            None => ComparisonContext::new(comparison, &scope.base_revision, &scope.head_revision),
        }
    }

    pub(super) fn remove_finding(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if self.review.findings.remove(id).is_some() {
            if self.review.column.findings.chosen.as_ref() == Some(id) {
                self.review.column.findings.chosen = None;
            }
            if self.review.findings.notice().is_none() {
                self.review.findings.say("Finding removed.");
            }
            self.push_findings(cx);
        }
    }
}
