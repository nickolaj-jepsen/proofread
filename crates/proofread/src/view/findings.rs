//! Writing, placing and keeping findings in the workspace.
//!
//! The workspace owns the open draft; the detail region draws the findings it
//! is given and reports what the reviewer asked for. Every command here is a
//! change to local state and nothing else: no request is made, nothing is sent,
//! and no file is marked read.

use proofread_review::{ComparisonContext, FindingId, ReviewKey};
use proofread_review_id::branch_draft_key;

use super::*;
use crate::scope::ReviewScope;
use proofread_ui_reader::composer::Scope;
use proofread_ui_reader::detail::{DetailAsk, DetailEvent};
use proofread_ui_reader::pick::LinePick;

impl Proofread {
    /// The review the workspace shows, when it is one a draft can belong to:
    /// a branch comparison of a local repository, or a pull request.
    ///
    /// A single commit, the sample and a list of several reviews have no draft:
    /// a finding needs a review it can be a private part of.
    ///
    /// A review that is being brought back after a restart, and cannot be shown
    /// yet or at all, keeps the draft it had: the draft belongs to the review,
    /// not to a comparison that has been read.
    pub(super) fn review_scope(&self, cx: &App) -> Option<ReviewScope> {
        self.shown_scope(cx).or_else(|| self.resume_scope())
    }

    /// The draft of the review that is on screen, and only that one.
    pub(super) fn shown_scope(&self, cx: &App) -> Option<ReviewScope> {
        if let Some(branch) = &self.review.branch {
            // The review's own request names it, whatever scope is shown.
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

    /// Open the draft of the review on screen, and hand its findings to the
    /// detail region. Cheap when nothing changed.
    pub(super) fn sync_findings(&mut self, cx: &mut Context<Self>) {
        let scope = self.review_scope(cx);
        if self.review.findings.follow(scope) {
            // What was said about the review that was closed or replaced is not
            // said about this one: the draft's and the coverage's own notices
            // are dropped by their `follow`, and these are the window's.
            self.review.analyzers.clear_status();
            self.review.runs.reset();
            self.review.file_filter.note = None;
            // A composer belongs to the review it was opened in.
            self.push_composer(cx);
        }
        self.push_findings(cx);
    }

    pub(super) fn push_findings(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .review
            .findings
            .draft()
            .map(|draft| draft.findings().to_vec());
        let stands = self.review.findings.stands(self.reviewing_uncommitted());
        // The review the reader's controls are drawn for, handed over with what
        // they act on: an ask drawn from one review is judged by this key, not
        // by whichever review is open when it arrives.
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

    /// Whether the open draft is not the one of the review on screen.
    pub(super) fn findings_are_stale(&self, cx: &App) -> bool {
        self.review.findings.scope() != self.review_scope(cx).as_ref()
    }

    /// Whether `owner` names the review whose draft is open.
    ///
    /// A control drawn for one review can be clicked after another has been
    /// opened: the region hands the ask back in the name of the review whose
    /// drawing made it, and draft-local names (`finding-1`, a path, a thread
    /// id) collide between reviews. Only the review it was drawn for answers it.
    pub(super) fn owns_draft(&self, owner: Option<&ReviewKey>) -> bool {
        self.review.findings.key() == owner
    }

    /// Answer what the detail region asked about findings.
    pub(super) fn on_detail_event(
        &mut self,
        ask: &DetailAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What names a place in one review's draft is answered only by that
        // review. Everything else is about how the reviewer reads, or carries
        // the review it belongs to itself.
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
            DetailEvent::Narrow(ask) => self.on_narrow_ask(*ask, window, cx),
            DetailEvent::FollowFile => {
                if self.follow.is_some() {
                    self.return_to_review(cx);
                } else {
                    self.follow_selected_file(window, cx);
                }
            }
            DetailEvent::LeftAfterItsEnd {
                review,
                file,
                change,
            } => self.mark_left_file(review, file, change.clone(), cx),
        }
    }

    /// The comparison on screen as a finding records it, once there is a draft
    /// to write in.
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
            // A commit has no findings: the key that writes one does nothing.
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
        Some(ComparisonContext::new(
            &comparison,
            scope.base_revision,
            scope.head_revision,
        ))
    }

    /// Write a finding on the whole change.
    pub(super) fn write_on_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose(Scope::Change, None, window, cx);
    }

    /// Write a finding on the file the diff shows, whatever kind of change it is.
    pub(super) fn write_on_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compose(Scope::File, None, window, cx);
    }

    /// Write a finding on a line: the one given, or the one selected in the diff.
    ///
    /// With nothing selected the first line of the change the reviewer is on is
    /// selected first, and the composer opens under it.
    pub(super) fn write_on_line(
        &mut self,
        pick: Option<LinePick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.compose(Scope::Line, pick, window, cx);
    }

    /// Place an unmatched finding on the line the reviewer selected in the diff.
    ///
    /// The reviewer chooses; nothing is guessed. The finding keeps what it was
    /// written on as history, and the new place is a new anchor.
    pub(super) fn place_unmatched(&mut self, id: &FindingId, cx: &mut Context<Self>) {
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
        match self.review.findings.place_on_line(
            id,
            &comparison,
            &against,
            &file,
            pick.side,
            pick.line,
        ) {
            Ok(()) => {
                if self.review.findings.notice().is_none() {
                    self.review.findings.say(format!(
                        "The finding is now on line {} of {}. What it was written on is \
                         kept with it.",
                        pick.line, pick.path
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

    /// Keep an unmatched finding as it is: still a line finding, labelled, and
    /// not placed anywhere.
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

    /// The comparison on screen as the findings now stand on it.
    pub(super) fn current_context(&self, cx: &App) -> Option<ComparisonContext> {
        let scope = self.shown_scope(cx)?;
        let comparison = self.detail.read(cx).comparison()?;
        Some(ComparisonContext::new(
            comparison,
            scope.base_revision,
            scope.head_revision,
        ))
    }

    pub(super) fn remove_finding(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if self.review.findings.remove(id).is_some() {
            if self.review.column.findings.chosen.as_ref() == Some(id) {
                self.review.column.findings.chosen = None;
            }
            // The notice from the save, when it failed, is the one to keep.
            if self.review.findings.notice().is_none() {
                self.review.findings.say("Finding removed.");
            }
            self.push_findings(cx);
        }
    }
}
