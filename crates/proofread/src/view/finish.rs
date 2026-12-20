use proofread_ui_findings::words as finding_words;
use std::rc::Rc;

use gpui_kit::{App, Window};
use proofread_extensions::{ForgeSubmission, PreparedSubmission, SubmitRefusal};
use proofread_preferences::{FINISH_ON, FinishOn};
use proofread_review::{
    Delivery, Destination, FindingId, Inclusion, Shown, Submission, SubmissionProblem,
    SubmittedPlace, Verdict,
};

use super::accounts::{AccountTask, account_advice, needs_an_account};
use super::finish_handoff::HandoffInputs;
use super::finish_history::Settle;
use super::finish_panel::{
    FinishDestination, FinishEvent, FinishInputs, FinishIntents, FinishPanel, Groups, Row, Stage,
    accepted_words, side_words,
};
use super::*;
use crate::publications::Outcome;
use crate::scope::ReviewScope;
use proofread_clock::describe_time;
use proofread_keys::key_text;

#[derive(Default)]
pub(super) struct SubmissionState {
    in_flight: Option<ReviewScope>,
    /// The provider and address the attempt was prepared for. Leaving the
    /// review resets the visit, but not the attempt: its answer still belongs
    /// here only when the host's submission names the same place.
    attempt: Option<(String, String)>,
    /// The submission the provider was last asked to prepare. A request is made
    /// again only when what the reviewer has decided differs from it, so a
    /// failure or a pause is never retried in a loop.
    requested: Option<Submission>,
    /// The account it was prepared for, by when that one last changed.
    requested_for: u64,
}

pub(super) fn new_finish_panel(cx: &mut Context<Proofread>) -> (Entity<FinishPanel>, Subscription) {
    let this = cx.weak_entity();
    let intents: FinishIntents = Rc::new(move |event, window, cx| {
        this.update(cx, |this, cx| this.apply_finish_event(event, window, cx))
            .ok();
    });
    let panel = cx.new(|cx| FinishPanel::new(intents, cx));
    let observer = cx.observe(&panel, |_, _, cx| cx.notify());
    (panel, observer)
}

impl Proofread {
    pub(super) fn open_finish_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if !self.is_forge_review() || self.review.findings.draft().is_none() {
            self.review.findings.say(
                "The publication history belongs to a pull request. Open one first; a local \
                 branch review sends nothing.",
            );
            cx.notify();
            return;
        }
        self.open_finish_panel_on(FinishDestination::GitHub, window, cx);
        self.review
            .finish
            .update(cx, |panel, _| panel.show_history());
        cx.notify();
    }

    /// The panel is not being updated while this runs.
    fn apply_finish_event(
        &mut self,
        event: FinishEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FinishEvent::Destination(destination) => self.set_destination(destination, window, cx),
            FinishEvent::Close => self.close_submission(window, cx),
            FinishEvent::Connect => {
                self.open_account_of_review(AccountTask::Finish, window, cx);
            }
            FinishEvent::GoToOpenFinding => {
                if self.composer_open() {
                    self.focus_composer(window, cx);
                } else {
                    self.focus_reply(window, cx);
                }
            }
            FinishEvent::Verdict(verdict) => self.choose_verdict(verdict, cx),
            FinishEvent::Summary(typed) => {
                // A summary event can arrive after the forge accepted the
                // review: the receipt is not a form, so it changes no draft.
                if !self.review.finish.read(cx).workflow().is_composing() {
                    return;
                }
                let kept = self.review.findings.set_summary(&typed).is_ok();
                self.review
                    .finish
                    .update(cx, |panel, cx| panel.summary_changed(kept, cx));
                cx.notify();
            }
            FinishEvent::Tick(id) => self.toggle_tick(&id, cx),
            FinishEvent::SendAgain(id) => self.send_again(&id, cx),
            FinishEvent::Settle(settle) => self.settle_by_reviewer(settle, window, cx),
            FinishEvent::PrepareAgain => self.prepare_again(cx),
            FinishEvent::UpdateReview => self.run_command("update-review", window, cx),
            FinishEvent::Send => self.send_review(cx),
            FinishEvent::StartAnother => self.start_another_review(window, cx),
            FinishEvent::BackToRepository => self.leave_for_repository(window, cx),
            FinishEvent::HandoffTick(id) => self.toggle_handoff_tick(&id, cx),
            FinishEvent::HandoffOutcome(typed) => self.outcome_changed(&typed, cx),
            FinishEvent::HandoffNextFormat => self.next_handoff_format(window, cx),
            FinishEvent::HandoffReadCommits => self.retry_handoff_commits(window, cx),
            // The panel decides from the inputs it holds, so give it what is
            // true now: a click may arrive before the next frame is drawn.
            FinishEvent::HandoffCopy => {
                self.push_finish_inputs(cx);
                if self
                    .review
                    .finish
                    .update(cx, |panel, cx| panel.copy_handoff(cx))
                {
                    self.mark_handoff_copied();
                }
            }
            FinishEvent::HandoffSave => {
                self.push_finish_inputs(cx);
                self.review
                    .finish
                    .update(cx, |panel, cx| panel.save_handoff(cx));
            }
        }
    }

    fn focus_finish(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.review.finish.read(cx).focus_handle().clone();
        focus.focus(window, cx);
    }

    fn settle_by_reviewer(&mut self, settle: Settle, window: &mut Window, cx: &mut Context<Self>) {
        let Settle { id, on_forge } = settle;
        let id = id.as_str();
        let provider = self.opened_provider_title(cx);
        match self
            .review
            .findings
            .ledger_mut()
            .settle_by_reviewer(id, on_forge)
        {
            Ok(ids) => {
                if on_forge {
                    self.review.findings.settle_send_again(&ids);
                    self.review.findings.say(format!(
                        "Recorded as sent, by you: Proofread could not confirm it with \
                         {provider}. Its findings are no longer selected."
                    ));
                } else {
                    self.review.findings.say(
                        "Recorded as not submitted, by you. Its findings stay private and \
                         selected as they were.",
                    );
                }
                if self.review.finish.read(cx).workflow().is_composing() {
                    self.review.finish.update(cx, |panel, _| panel.settled());
                }
                self.push_findings(cx);
            }
            Err(why) => self.review.findings.say(why),
        }
        self.focus_finish(window, cx);
        cx.notify();
    }

    pub(super) fn is_forge_review(&self) -> bool {
        self.review.branch.is_none() && matches!(self.active, Some(ActiveSource::Forge { .. }))
    }

    pub(super) fn writing_is_open(&self) -> bool {
        self.composer_open() || self.discussion_editor_open()
    }

    fn toggle_tick(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if !self.review.finish.read(cx).workflow().is_composing() {
            return;
        }
        let result = match self.review.findings.inclusion(Destination::Forge, id) {
            Some(Inclusion::In) => self.review.findings.leave_out(Destination::Forge, id),
            Some(Inclusion::LeftOut) => self.review.findings.put_in(Destination::Forge, id),
            _ => return,
        };
        if result.is_ok() {
            self.review
                .finish
                .update(cx, |panel, _| panel.selection_changed());
        }
        cx.notify();
    }

    fn send_again(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if !self.review.finish.read(cx).workflow().is_composing() {
            return;
        }
        if matches!(
            self.review.findings.inclusion(Destination::Forge, id),
            Some(Inclusion::Delivered(_) | Inclusion::LeftOut)
        ) && self.review.findings.put_in(Destination::Forge, id).is_ok()
        {
            self.review
                .finish
                .update(cx, |panel, _| panel.selection_changed());
        }
        cx.notify();
    }

    /// Where the reviewer set it to start; an open panel stays where it is.
    pub(super) fn open_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finish_is_open(cx) {
            self.focus_finish(window, cx);
            return;
        }
        let start = match self.preferences.read(cx).get(&FINISH_ON) {
            FinishOn::GitHub => FinishDestination::GitHub,
            FinishOn::Handoff => FinishDestination::Handoff,
        };
        self.open_finish(start, window, cx);
    }

    /// On the handoff side when the review cannot be sent to the forge.
    pub(super) fn open_finish(
        &mut self,
        wanted: FinishDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_findings(cx);
        let say = |this: &mut Self, words: &str, cx: &mut Context<Self>| {
            this.review.findings.say(words);
            cx.notify();
        };
        if self.review.findings.draft().is_none() {
            return say(
                self,
                "Open a pull request or compare two branches first: a review is finished from \
                 the one on screen.",
                cx,
            );
        }
        let destination = if self.github_unavailable(cx).is_some() {
            FinishDestination::Handoff
        } else {
            wanted
        };
        self.open_finish_panel_on(destination, window, cx);
    }

    pub(super) fn github_unavailable(&self, cx: &App) -> Option<String> {
        if self.review.branch.is_some() {
            return Some(
                "A local branch review has no pull request to send a review to. Hand \
                 your findings to an agent instead."
                    .to_owned(),
            );
        }
        if !self.is_forge_review() {
            return Some(
                "A review is sent to the pull request on screen; none is open.".to_owned(),
            );
        }
        self.extensions.read(cx).forge_submit_support().err()
    }

    pub(super) fn open_finish_panel_on(
        &mut self,
        destination: FinishDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.finish_is_open(cx) {
            self.set_destination(destination, window, cx);
            self.focus_finish(window, cx);
            return;
        }
        self.review.findings.clear_notice();
        self.review.findings.settle_hand_again();
        self.review.submission.requested = None;
        let kept = self
            .review
            .findings
            .draft()
            .and_then(|draft| draft.verdict())
            .filter(|verdict| {
                self.extensions
                    .read(cx)
                    .forge_submit_support()
                    .is_ok_and(|offered| offered.contains(verdict))
            });
        self.review
            .finish
            .update(cx, |panel, _| panel.reset(destination, kept));
        self.reset_handoff(cx);
        self.review.findings.ledger_mut().reload();
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        let summary = self
            .review
            .findings
            .draft()
            .map(|draft| draft.summary(Destination::Forge).to_owned())
            .unwrap_or_default();
        let outcome = self
            .review
            .findings
            .draft()
            .map(|draft| draft.summary(Destination::Handoff).to_owned())
            .unwrap_or_default();
        self.review
            .finish
            .update(cx, |panel, cx| panel.open(summary, outcome, window, cx));
        self.focus_finish(window, cx);
        self.advance_handoff(window, cx);
        cx.notify();
    }

    pub(super) fn choose_verdict(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        let panel = self.review.finish.read(cx);
        if !panel.is_open()
            || panel.destination() != FinishDestination::GitHub
            || !panel.workflow().is_composing()
            || self.sending(cx)
        {
            return;
        }
        let offered = self
            .extensions
            .read(cx)
            .forge_submit_support()
            .is_ok_and(|verdicts| verdicts.contains(&verdict));
        let refusal = (!offered).then(|| {
            format!(
                "{} does not take the verdict {}, so it is not offered. Choose one of the \
                 others.",
                self.opened_provider_title(cx),
                verdict.words()
            )
        });
        if let Some(chosen) = self
            .review
            .finish
            .update(cx, |panel, _| panel.choose_verdict(verdict, refusal))
        {
            self.review.findings.set_verdict(Some(chosen));
        }
        cx.notify();
    }

    fn sending(&self, cx: &App) -> bool {
        matches!(
            self.extensions.read(cx).forge_submission(),
            Some(
                ForgeSubmission::Sending
                    | ForgeSubmission::Checking {
                        before_send: true,
                        ..
                    }
            )
        )
    }

    pub(super) fn set_destination(
        &mut self,
        destination: FinishDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review.finish.read(cx).destination() == destination {
            return;
        }
        if destination == FinishDestination::GitHub && self.github_unavailable(cx).is_some() {
            return;
        }
        self.review
            .finish
            .update(cx, |panel, _| panel.set_destination(destination));
        match destination {
            FinishDestination::Handoff => {
                self.review
                    .finish
                    .update(cx, |panel, _| panel.clear_handoff_note());
                self.advance_handoff(window, cx);
            }
            FinishDestination::GitHub => self.release_handoff_side(cx),
        }
        cx.notify();
    }

    fn plan_submission(&self, cx: &App) -> Result<Submission, Vec<String>> {
        let Some(verdict) = self.review.finish.read(cx).verdict() else {
            return Err(vec!["Choose a verdict first.".to_owned()]);
        };
        let (Some(draft), Some(scope)) =
            (self.review.findings.draft(), self.review.findings.scope())
        else {
            return Err(vec!["There is no draft to submit.".to_owned()]);
        };
        Submission::of_draft(
            draft,
            Destination::Forge,
            &self.review.findings.held(),
            verdict,
            &scope.base_revision,
            &scope.head_revision,
        )
        .map_err(|problems| problems.iter().map(SubmissionProblem::message).collect())
    }

    pub(super) fn finish_is_stale(&self, cx: &App) -> bool {
        let state = &self.review.submission;
        let panel = self.review.finish.read(cx);
        panel.is_open()
            && panel.destination() == FinishDestination::GitHub
            && panel.workflow().is_composing()
            && !panel.typing_pending()
            && !panel.hold()
            && !self.sending(cx)
            && self.finish_is_askable(cx)
            && self.plan_submission(cx).is_ok_and(|plan| {
                state.requested.as_ref() != Some(&plan)
                    || state.requested_for != self.account_revision(cx)
            })
    }

    /// Changes with the account of the review on screen.
    fn account_revision(&self, cx: &App) -> u64 {
        let host = self.extensions.read(cx);
        host.forge_opened_address()
            .map_or(0, |(provider, _)| host.forge_account_revision(&provider))
    }

    fn finish_is_askable(&self, cx: &App) -> bool {
        let host = self.extensions.read(cx);
        let Some((provider, _)) = host.forge_opened_address() else {
            return false;
        };
        host.forge_submit_support().is_ok()
            && host.forge_account_connected(&provider)
            && self.review.findings.ledger().problem().is_none()
    }

    pub(super) fn prepare_finish(&mut self, cx: &mut Context<Self>) {
        if !self.finish_is_open(cx)
            || !self.review.finish.read(cx).workflow().is_composing()
            || self.sending(cx)
        {
            return;
        }
        let Ok(submission) = self.plan_submission(cx) else {
            return;
        };
        self.review.submission.requested = Some(submission.clone());
        self.review.submission.requested_for = self.account_revision(cx);
        if let Some(scope) = self.review.findings.scope() {
            self.review
                .findings
                .ledger()
                .journal()
                .aim(scope.key.clone());
        }
        // A terminal answer that arrived before this visit asked anything is
        // settled in its own history first: cancelling the host's submission to
        // make room for this one must not overwrite it.
        let (terminal, address) = {
            let host = self.extensions.read(cx);
            (
                host.forge_submission().filter(|state| {
                    matches!(
                        state,
                        ForgeSubmission::Accepted(_)
                            | ForgeSubmission::NotSubmitted { .. }
                            | ForgeSubmission::Unknown { .. }
                            | ForgeSubmission::Paused(_)
                            | ForgeSubmission::Failed(_)
                    )
                }),
                host.forge_submission_address(),
            )
        };
        let ours = self.attempt_is_ours(address.as_ref());
        if terminal.is_some() && !ours {
            self.settle_attempt(terminal.as_ref(), false, cx);
        }
        let asked = self.extensions.update(cx, |host, cx| {
            host.cancel_forge_submission(cx);
            host.prepare_forge_submission(submission, cx)
        });
        match asked {
            Ok(()) => {
                self.review
                    .finish
                    .update(cx, |panel, _| panel.set_problem(None));
                self.review.submission.in_flight = self.review.findings.scope().cloned();
                self.review.submission.attempt = self
                    .extensions
                    .read(cx)
                    .forge_opened_address()
                    .map(|(provider, address)| (provider.to_owned(), address.to_owned()));
            }
            Err(SubmitRefusal::AccountRequired) => {
                let problem = format!(
                    "A review is posted as your {} account, and none is connected on this \
                     device. Connect one, then the review is prepared. Your summary, verdict \
                     and ticks are kept.",
                    self.opened_provider_title(cx)
                );
                self.review
                    .finish
                    .update(cx, |panel, _| panel.set_problem(Some(problem)));
            }
            Err(SubmitRefusal::Unavailable(why)) => self
                .review
                .finish
                .update(cx, |panel, _| panel.set_problem(Some(why))),
        }
        cx.notify();
    }

    pub(super) fn prepare_again(&mut self, cx: &mut Context<Self>) {
        if !self.review.finish.read(cx).workflow().is_composing() {
            return;
        }
        self.review.submission.requested = None;
        self.review
            .finish
            .update(cx, |panel, _| panel.prepare_again());
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        cx.notify();
    }

    fn send_blocker(&self, cx: &App) -> Option<String> {
        self.send_hold(&self.stage(cx), cx).map(|(why, _)| why)
    }

    /// What go-to button the held-back foot shows: only when the open writing
    /// is what holds the review back, named by what is open.
    fn open_writing_button(&self, held_by_writing: bool) -> Option<&'static str> {
        held_by_writing.then(|| {
            if self.composer_open() {
                "Go to open finding"
            } else {
                "Go to open reply"
            }
        })
    }

    /// Why the review cannot be sent, and whether that is the open writing.
    fn send_hold(&self, stage: &Stage, cx: &App) -> Option<(String, bool)> {
        self.send_blocker_text(stage, cx).map(|why| {
            let writing = self.writing_is_open()
                && self.review.finish.read(cx).destination() == FinishDestination::GitHub
                && self.review.findings.ledger().problem().is_none();
            (why, writing)
        })
    }

    fn send_blocker_text(&self, stage: &Stage, cx: &App) -> Option<String> {
        if self.review.finish.read(cx).destination() != FinishDestination::GitHub {
            return Some("Choose the GitHub review to send one.".to_owned());
        }
        // A history that cannot be read cannot be added to, and a review that
        // cannot be recorded is not sent.
        if let Some(problem) = self.review.findings.ledger().problem() {
            return Some(problem.to_owned());
        }
        if self.writing_is_open() {
            return Some("Save or close the open finding or reply first.".to_owned());
        }
        match stage {
            Stage::NoAccount => Some(format!(
                "Connect your {} account to send.",
                self.opened_provider_title(cx)
            )),
            Stage::Idle => Some(match self.plan_submission(cx) {
                Err(problems) => problems.join(" "),
                Ok(_) => "The request has not been prepared yet.".to_owned(),
            }),
            Stage::Working(words) => Some(format!("{words} Nothing has been sent.")),
            Stage::Sending(words) => Some((*words).to_owned()),
            Stage::Ready { current: false, .. } => Some(
                "The request is out of date; it is prepared again when you stop typing.".to_owned(),
            ),
            Stage::Ready { current: true, .. } => None,
            Stage::Outcome(_) => {
                Some("The request was not sent. Prepare it again to send it.".to_owned())
            }
            Stage::Accepted(_) => {
                Some("This review was sent. Start another review to send one more.".to_owned())
            }
        }
    }

    fn stage(&self, cx: &App) -> Stage {
        let state = self.review.finish.read(cx);
        if let Some(sent) = state.accepted() {
            return Stage::Accepted(Box::new(sent.clone()));
        }
        let host = self.extensions.read(cx);
        let connected = host
            .forge_opened_address()
            .is_some_and(|(provider, _)| host.forge_account_connected(&provider));
        if !connected {
            return Stage::NoAccount;
        }
        let submission = host.forge_submission();
        let ours = self.attempt_is_ours(host.forge_submission_address().as_ref());
        match submission {
            None => Stage::Idle,
            Some(_) if !ours => Stage::Idle,
            Some(ForgeSubmission::Checking { before_send: true }) => {
                Stage::Sending("Checking that the pull request has not moved before sending.")
            }
            Some(ForgeSubmission::Sending) => Stage::Sending("Sending the review"),
            Some(ForgeSubmission::Checking { .. }) => {
                Stage::Working("Reading where the pull request is now.")
            }
            Some(ForgeSubmission::Preparing) => Stage::Working("Preparing the request."),
            Some(ForgeSubmission::Confirm(prepared)) => {
                let current = !state.typing_pending()
                    && self
                        .plan_submission(cx)
                        .is_ok_and(|plan| plan == *prepared.submission());
                Stage::Ready { prepared, current }
            }
            Some(other) => match self.outcome_words(&other, cx) {
                Some(words) => Stage::Outcome(words),
                None => Stage::Idle,
            },
        }
    }

    pub(super) fn send_review(&mut self, cx: &mut Context<Self>) {
        if !self.finish_is_open(cx)
            || !self.review.finish.read(cx).workflow().is_composing()
            || self.send_blocker(cx).is_some()
        {
            return;
        }
        self.extensions
            .update(cx, |host, cx| host.confirm_forge_submission(cx));
    }

    fn start_another_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.finish.read(cx).workflow().is_composing() {
            return;
        }
        self.review.submission.requested = None;
        self.review.submission.in_flight = None;
        self.review.submission.attempt = None;
        self.review.findings.clear_notice();
        self.review
            .finish
            .update(cx, |panel, _| panel.start_another());
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        self.focus_finish(window, cx);
        cx.notify();
    }

    fn leave_for_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.branch.is_none() {
            self.close_submission(window, cx);
            return;
        }
        self.close_submission(window, cx);
        self.back_to_repository(window, cx);
    }

    pub(super) fn close_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.findings.acknowledge_released();
        self.review.finish.update(cx, |panel, _| panel.close());
        self.release_handoff_side(cx);
        // A confirmed attempt has not been recalled by closing the panel: it
        // either is already posted and settles in the history it was sent from,
        // or is still being checked before sending, and stays this review's.
        // Anything else - a form, a pause, an outcome - is let go.
        let on_its_way = matches!(
            self.extensions.read(cx).forge_submission(),
            Some(
                ForgeSubmission::Checking { before_send: true }
                    | ForgeSubmission::Preparing
                    | ForgeSubmission::Sending
            )
        );
        if !on_its_way {
            self.extensions
                .update(cx, |host, cx| host.cancel_forge_submission(cx));
            self.review.submission.in_flight = None;
            self.review.submission.attempt = None;
        }
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn finish_fits(&self, window: &Window) -> bool {
        let rem = window.rem_size();
        let taken = if self.sidebar_shown() {
            self.effective_sidebar_width(window)
        } else {
            gpui_kit::Pixels::ZERO
        };
        window.viewport_size().width - taken
            >= HISTORY_MIN_WIDTH.to_pixels(rem)
                + DETAIL_MIN_WIDTH.to_pixels(rem)
                + crate::FINISH_MIN_WIDTH.to_pixels(rem)
    }

    /// Whether the list column still leaves a useful diff beside the open
    /// Finish review panel.
    pub(super) fn list_column_fits_with_finish(&self, window: &Window) -> bool {
        let rem = window.rem_size();
        let taken = if self.sidebar_shown() {
            self.effective_sidebar_width(window)
        } else {
            gpui_kit::Pixels::ZERO
        };
        window.viewport_size().width - taken
            >= HISTORY_MIN_WIDTH.to_pixels(rem)
                + crate::DIFF_USEFUL_WIDTH.to_pixels(rem)
                + crate::FINISH_INITIAL_WIDTH.to_pixels(rem)
    }

    pub(super) fn finish_is_open(&self, cx: &App) -> bool {
        self.review.finish.read(cx).is_open()
    }

    pub(super) fn finish_is_closed_reason(&self, cx: &App) -> Option<String> {
        if !self.finish_is_open(cx) {
            return Some("Open Finish review first.".to_owned());
        }
        if !self.review.finish.read(cx).workflow().is_composing() {
            return Some(
                "This review was sent. Start another review to choose a new verdict.".to_owned(),
            );
        }
        None
    }

    pub(super) fn send_unavailable(&self, cx: &App) -> Option<String> {
        self.finish_is_closed_reason(cx)
            .or_else(|| self.send_blocker(cx))
    }

    /// Whether what came of the last attempt is the account's doing.
    pub(super) fn submission_needs_an_account(&self, cx: &App) -> bool {
        match self.extensions.read(cx).forge_submission() {
            Some(ForgeSubmission::Failed(failure)) => needs_an_account(&failure),
            Some(ForgeSubmission::NotSubmitted { needs_account, .. }) => needs_account,
            _ => false,
        }
    }

    fn attempt_is_ours(&self, address: Option<&(String, String)>) -> bool {
        let Some(address) = address else {
            return false;
        };
        let Some(sent_from) = self.review.submission.in_flight.as_ref() else {
            return false;
        };
        self.review.submission.attempt.as_ref() == Some(address)
            && self
                .review
                .findings
                .scope()
                .is_some_and(|open| open.same_review(sent_from))
    }

    pub(super) fn advance_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (state, address) = {
            let host = self.extensions.read(cx);
            (host.forge_submission(), host.forge_submission_address())
        };
        let ours = self.attempt_is_ours(address.as_ref());
        // What came of a review that was sent is written down before anything
        // is said about it.
        self.settle_attempt(state.as_ref(), ours, cx);
        let Some(state) = state else {
            return;
        };
        if !ours {
            if !matches!(
                state,
                ForgeSubmission::Confirm(_)
                    | ForgeSubmission::Checking { .. }
                    | ForgeSubmission::Preparing
                    | ForgeSubmission::Sending
            ) {
                self.extensions
                    .update(cx, |host, cx| host.cancel_forge_submission(cx));
            }
            return;
        }
        match state {
            ForgeSubmission::Accepted(sent) => {
                let ids: Vec<FindingId> = sent
                    .findings()
                    .iter()
                    .map(|found| found.id().clone())
                    .collect();
                let same_draft = self
                    .review
                    .submission
                    .in_flight
                    .as_ref()
                    .zip(self.review.findings.scope())
                    .is_some_and(|(sent_from, open)| sent_from.same_review(open));
                if same_draft {
                    self.review.findings.settle_send_again(&ids);
                    let _ = self.review.findings.set_summary("");
                    self.review.findings.set_verdict(None);
                    if let Some(summary) = self.review.finish.read(cx).summary().cloned() {
                        summary.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    self.push_findings(cx);
                }
                self.review.submission.in_flight = None;
                self.review.submission.requested = None;
                self.review.submission.attempt = None;
                let words = accepted_words(&sent, &self.opened_provider_title(cx));
                self.review
                    .finish
                    .update(cx, |panel, _| panel.accept(*sent));
                if !self.finish_is_open(cx) {
                    self.review.findings.say(words);
                } else {
                    self.focus_finish(window, cx);
                }
                self.extensions
                    .update(cx, |host, cx| host.cancel_forge_submission(cx));
            }
            ForgeSubmission::NotSubmitted { .. }
            | ForgeSubmission::Unknown { .. }
            | ForgeSubmission::Paused(_)
            | ForgeSubmission::Failed(_) => {
                if matches!(
                    state,
                    ForgeSubmission::NotSubmitted { .. } | ForgeSubmission::Unknown { .. }
                ) {
                    self.review
                        .finish
                        .update(cx, |panel, _| panel.hold_outcome());
                }
                if !self.finish_is_open(cx) {
                    if let Some(words) = self.outcome_words(&state, cx) {
                        self.review.findings.say(words);
                    }
                    self.extensions
                        .update(cx, |host, cx| host.cancel_forge_submission(cx));
                }
            }
            ForgeSubmission::Confirm(_)
            | ForgeSubmission::Checking { .. }
            | ForgeSubmission::Preparing
            | ForgeSubmission::Sending => {}
        }
    }

    /// The answer is applied to that attempt and no other, in that review's
    /// history, whichever review is on screen now. A review that stopped being
    /// followed with no answer read is not confirmed: it may have arrived.
    fn settle_attempt(
        &mut self,
        state: Option<&ForgeSubmission>,
        ours: bool,
        cx: &mut Context<Self>,
    ) -> Option<ReviewKey> {
        let journal = self.review.findings.ledger().journal().clone();
        journal.in_flight()?;
        let outcome = match state {
            Some(ForgeSubmission::Sending) => return None,
            Some(ForgeSubmission::Accepted(sent)) => Outcome::Confirmed {
                review_id: sent.review_id().map(str::to_owned),
                url: sent.url().map(str::to_owned),
                at: sent.sent_at(),
            },
            Some(ForgeSubmission::NotSubmitted { why, .. }) => Outcome::NotSubmitted(why.clone()),
            Some(ForgeSubmission::Unknown { why }) => Outcome::NotConfirmed(why.clone()),
            _ => Outcome::NotConfirmed(format!(
                "Proofread stopped following the review before an answer was read, so it is \
                     not known whether {} received it.",
                self.opened_provider_title(cx)
            )),
        };
        let confirmed = matches!(outcome, Outcome::Confirmed { .. });
        let (key, result) = journal.settle(outcome)?;
        match result {
            Ok(records) => self.review.findings.ledger_mut().adopt(&key, records),
            Err(why) => {
                let words = format!(
                    "The answer could not be written to the publication history ({why}). {}",
                    if confirmed {
                        format!(
                            "{} did accept the review; it is not in the history on this device.",
                            self.opened_provider_title(cx)
                        )
                    } else {
                        "The attempt stays recorded as not confirmed.".to_owned()
                    }
                );
                if ours {
                    let record = words.clone();
                    self.review
                        .finish
                        .update(cx, |panel, _| panel.set_record_problem(record));
                    self.review.findings.say(words);
                }
            }
        }
        self.push_findings(cx);
        Some(key)
    }

    fn outcome_words(&self, state: &ForgeSubmission, cx: &App) -> Option<String> {
        let address = self
            .extensions
            .read(cx)
            .forge_opened_address()
            .map(|(_, url)| url);
        Some(match state {
            ForgeSubmission::Paused(moved) => {
                let now = moved.now();
                let was = moved.pinned();
                let mut changed = Vec::new();
                if was.1 != now.1 {
                    changed.push(format!("head {} → {}", was.1, now.1));
                }
                if was.0 != now.0 {
                    changed.push(format!("base {} → {}", was.0, now.0));
                }
                format!(
                    "The pull request moved since you started reading it ({}). Nothing was sent. \
                     Update the review ({}), then send again; your summary, verdict \
                     and ticks are kept.",
                    changed.join("; "),
                    key_text(&crate::UpdateReview, cx).unwrap_or_default()
                )
            }
            ForgeSubmission::Failed(failure) => {
                let next = if needs_an_account(failure) {
                    format!(" {}", account_advice(failure))
                } else {
                    String::new()
                };
                format!(
                    "The request could not be prepared, and nothing was sent. {}{next} Your \
                     summary, verdict and ticks are kept.",
                    failure.message()
                )
            }
            ForgeSubmission::NotSubmitted { why, .. } => format!(
                "The review was not accepted and nothing was published. {why} Your summary, \
                 verdict and ticks are kept. It is recorded as not submitted in the \
                 publication history below."
            ),
            ForgeSubmission::Unknown { why } => {
                let check = address
                    .map(|url| format!(" Check the pull request before trying again: {url}."))
                    .unwrap_or_default();
                format!(
                    "{why}{check} Proofread does not send it again by itself. Your summary, \
                     verdict and ticks are kept. It is recorded as not confirmed in the \
                     publication history below, where you can settle it after checking."
                )
            }
            _ => return None,
        })
    }

    fn finish_groups(&self, prepared: Option<&PreparedSubmission>, cx: &App) -> Groups {
        let mut groups = Groups::default();
        let Some(draft) = self.review.findings.draft() else {
            return groups;
        };
        let provider = self.opened_provider_title(cx);
        let held = self.review.findings.held();
        for finding in draft.findings() {
            let id = finding.id().clone();
            let Some(state) = draft.inclusion(Destination::Forge, &id, &held) else {
                continue;
            };
            let standing = self.review.findings.standing(&id);
            let warning = (state == Inclusion::In)
                .then(|| standing.resend_warning())
                .flatten();
            let row = |ticked| Row {
                id: id.clone(),
                place: finding_words::place(finding),
                text: finding.text().to_owned(),
                ticked,
                warning: warning.clone(),
                again: None,
            };
            let sent = standing.sent.last().map(|(record, _)| {
                format!(
                    "sent {} with {}",
                    describe_time(record.at()),
                    record.verdict.words()
                )
            });
            let already = |ticked: bool| {
                let mut row = row(ticked);
                if let Some(sent) = &sent {
                    row.place = format!("{} · {sent}", row.place);
                }
                row.again = (!ticked).then(|| {
                    format!(
                        "Send again: put this finding back in the review. It is already on \
                         {provider}, sent {}; sending it again posts a second copy, and \
                         {provider} is not asked to deduplicate.",
                        standing
                            .sent
                            .last()
                            .map(|(record, _)| describe_time(record.at()))
                            .unwrap_or_default()
                    )
                });
                row
            };
            match state {
                Inclusion::In | Inclusion::LeftOut if standing.was_sent() => {
                    groups.already.push(already(state == Inclusion::In));
                }
                Inclusion::In | Inclusion::LeftOut => {
                    let ticked = state == Inclusion::In;
                    if ticked && let Some(prepared) = prepared {
                        if let Some(comment) = prepared
                            .comments()
                            .iter()
                            .find(|comment| comment.finding() == &id)
                        {
                            let mut place = format!(
                                "{} · line {} · {}",
                                comment.path(),
                                comment.line(),
                                side_words(comment.side())
                            );
                            if let Some(from) = comment.moved_from() {
                                place.push_str(&format!(" · moved from line {from}"));
                            }
                            groups.lines.push(Row {
                                id: id.clone(),
                                place,
                                text: comment.body().to_owned(),
                                ticked,
                                warning: warning.clone(),
                                again: None,
                            });
                            continue;
                        }
                        if let Some(found) = prepared
                            .submission()
                            .findings()
                            .iter()
                            .find(|found| found.id() == &id)
                        {
                            let place = match found.place() {
                                SubmittedPlace::File { path } => format!("file {path}"),
                                _ => "the whole comparison".to_owned(),
                            };
                            groups.body.push(Row {
                                id: id.clone(),
                                place,
                                text: found.text().to_owned(),
                                ticked,
                                warning: warning.clone(),
                                again: None,
                            });
                            continue;
                        }
                    }
                    match finding.shown() {
                        Shown::Line(..) => groups.lines.push(row(ticked)),
                        _ => groups.body.push(row(ticked)),
                    }
                }
                Inclusion::Delivered(Delivery::Sent) => groups.already.push(already(false)),
                Inclusion::Delivered(Delivery::NotConfirmed) => {
                    let reason = standing
                        .uncertain
                        .last()
                        .map(|record| {
                            format!(
                                "An earlier attempt on {} may have reached {provider}. Check \
                                 the pull request first.",
                                describe_time(record.attempted_at)
                            )
                        })
                        .unwrap_or_else(|| {
                            format!(
                                "An earlier attempt may have reached {provider}. Check the \
                                 pull request first."
                            )
                        });
                    groups.not_confirmed.push((row(false), reason));
                }
                Inclusion::Unplaced => groups.cannot.push((
                    row(false),
                    "Cannot be sent: its line was not found in the updated review. Place it on \
                     a line, keep it as it is, or remove it."
                        .to_owned(),
                )),
            }
        }
        groups
    }

    pub(super) fn render_finish_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.review
            .finish
            .update(cx, |panel, cx| panel.render_panel(window, cx))
    }

    pub(super) fn push_finish_inputs(&self, cx: &mut Context<Self>) {
        if !self.finish_is_open(cx) {
            return;
        }
        let inputs = self.finish_inputs(cx);
        self.review
            .finish
            .update(cx, |panel, _| panel.set_inputs(inputs));
    }

    fn finish_inputs(&self, cx: &App) -> FinishInputs {
        let host = self.extensions.read(cx);
        let repository = host
            .forge_reviews()
            .and_then(|reviews| {
                reviews
                    .reviews()
                    .first()
                    .map(|review| super::review_header::forge_review_name(review.metadata()))
            })
            .unwrap_or_default();
        let stage = self.stage(cx);
        let prepared_current = match &stage {
            Stage::Ready {
                prepared,
                current: true,
            } => Some(prepared.as_ref()),
            _ => None,
        };
        let groups = self.finish_groups(prepared_current, cx);
        let hold = self.send_hold(&stage, cx);
        let ledger = self.review.findings.ledger();
        let handoff = if self.review.finish.read(cx).destination() == FinishDestination::Handoff {
            self.handoff_inputs(cx)
        } else {
            HandoffInputs::default()
        };
        FinishInputs {
            provider_title: self.opened_provider_title(cx),
            github_unavailable: self.github_unavailable(cx),
            repository,
            supported: host.forge_submit_support().unwrap_or_default(),
            head: self
                .review
                .findings
                .scope()
                .map(|scope| scope.head_revision.clone())
                .unwrap_or_default(),
            uncertain: ledger.uncertain().into_iter().cloned().collect(),
            narrowed: crate::findings::released_words(self.review.findings.released_by_update()),
            groups,
            records: ledger.records().to_vec(),
            history_problem: ledger.problem().map(str::to_owned),
            open_writing_button: self
                .open_writing_button(hold.as_ref().is_some_and(|(_, writing)| *writing)),
            blocker: hold.map(|(why, _)| why),
            paused: matches!(host.forge_submission(), Some(ForgeSubmission::Paused(_))),
            needs_account: self.submission_needs_an_account(cx),
            stage,
            handoff,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future as _;
    use std::task::{Context as PollContext, Poll, Waker};

    use gpui_kit::{AnyWindowHandle, TestAppContext};
    use proofread_comparison::{ComparisonId, SnapshotId};
    use proofread_extensions::ExtensionSources;
    use proofread_review::{
        ComparisonContext, Destination, FindingId, FindingTarget, Inclusion, ReviewId, ReviewKey,
        ReviewSourceId, Verdict,
    };

    use super::*;

    fn open_window(
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, AnyWindowHandle, Entity<Proofread>) {
        let directory = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir_all(directory.path().join("plugins")).expect("a plugin directory");
        std::fs::create_dir_all(directory.path().join("data")).expect("a data directory");
        let sources = ExtensionSources::at(
            directory.path().join("plugins"),
            directory.path().join("data"),
        );
        cx.update(crate::init);
        let opening = cx.update(|cx| crate::open_without_state_directory(sources, cx));
        cx.run_until_parked();
        let mut opening = std::pin::pin!(opening);
        let (handle, view) = match opening
            .as_mut()
            .poll(&mut PollContext::from_waker(Waker::noop()))
        {
            Poll::Ready(opened) => opened.expect("the Proofread window opens"),
            Poll::Pending => panic!("the Proofread window did not open"),
        };
        (directory, handle, view)
    }

    fn dispatch(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        view: &Entity<Proofread>,
        event: FinishEvent,
    ) {
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.apply_finish_event(event, window, cx));
        })
        .expect("the Proofread window");
    }

    fn seed(cx: &mut TestAppContext, view: &Entity<Proofread>) -> FindingId {
        cx.update(|cx| {
            view.update(cx, |view, _| {
                view.review.findings.follow(Some(ReviewScope {
                    key: ReviewKey::new(ReviewSourceId::new("test"), ReviewId::new("review")),
                    base_revision: "base".to_owned(),
                    head_revision: "head".to_owned(),
                }));
                let against = ComparisonContext::restore(
                    ComparisonId::new("comparison"),
                    SnapshotId::new("original"),
                    SnapshotId::new("modified"),
                    "base",
                    "head",
                );
                let finding = view
                    .review
                    .findings
                    .add("one finding", against, FindingTarget::Comparison)
                    .expect("a finding on the whole comparison");
                view.review
                    .findings
                    .set_summary("the first summary")
                    .expect("a summary");
                view.review.findings.set_verdict(Some(Verdict::Comment));
                finding
            })
        })
    }

    #[gpui_kit::test]
    fn a_delayed_edit_changes_nothing_while_the_receipt_is_shown(cx: &mut TestAppContext) {
        let (_directory, handle, view) = open_window(cx);
        let finding = seed(cx, &view);

        let plan = cx
            .update_window(handle, |_, window, cx| {
                view.update(cx, |view, cx| {
                    let summary = view
                        .review
                        .findings
                        .draft()
                        .map(|draft| draft.summary(Destination::Forge).to_owned())
                        .expect("an open draft");
                    view.review.finish.update(cx, |panel, cx| {
                        panel.open(summary, String::new(), window, cx);
                        panel.choose_verdict(Verdict::Comment, None);
                    });
                    view.review
                        .findings
                        .leave_out(Destination::Forge, &finding)
                        .expect("a finding to leave out");
                    let plan = view.plan_submission(cx).expect("the form plans a review");
                    view.review.submission.requested = Some(plan.clone());
                    plan
                })
            })
            .expect("the Proofread window");

        cx.update(|cx| {
            view.update(cx, |view, cx| {
                view.review
                    .finish
                    .update(cx, |panel, _| panel.hold_receipt_for_test());
            })
        });

        for event in [
            FinishEvent::Summary("a delayed summary".to_owned()),
            FinishEvent::Tick(finding.clone()),
            FinishEvent::SendAgain(finding.clone()),
            FinishEvent::PrepareAgain,
        ] {
            dispatch(cx, handle, &view, event);
        }

        cx.update(|cx| {
            view.update(cx, |view, cx| {
                let draft = view
                    .review
                    .findings
                    .draft()
                    .expect("the draft is still open");
                assert_eq!(
                    draft.summary(Destination::Forge),
                    "the first summary",
                    "a delayed summary does not change the draft"
                );
                assert_eq!(
                    view.review.findings.inclusion(Destination::Forge, &finding),
                    Some(Inclusion::LeftOut),
                    "a delayed tick or Send again does not change the selection"
                );
                assert_eq!(
                    view.review.submission.requested.as_ref(),
                    Some(&plan),
                    "a delayed Prepare again does not drop what is prepared"
                );
                assert!(
                    !view.review.finish.read(cx).workflow().is_composing(),
                    "the receipt is not turned back into a form"
                );
            })
        });

        cx.update(|cx| {
            view.update(cx, |view, cx| {
                view.review
                    .finish
                    .update(cx, |panel, _| panel.start_another());
            })
        });
        dispatch(
            cx,
            handle,
            &view,
            FinishEvent::Summary("the second summary".to_owned()),
        );
        dispatch(cx, handle, &view, FinishEvent::Tick(finding.clone()));
        assert_eq!(
            cx.update(|cx| view
                .read(cx)
                .review
                .findings
                .inclusion(Destination::Forge, &finding)),
            Some(Inclusion::In),
            "a tick in the form puts the finding back"
        );
        dispatch(cx, handle, &view, FinishEvent::SendAgain(finding.clone()));
        assert_eq!(
            cx.update(|cx| {
                view.read(cx)
                    .review
                    .findings
                    .draft()
                    .unwrap()
                    .summary(Destination::Forge)
                    .to_owned()
            }),
            "the second summary",
            "a summary in the form reaches the draft"
        );

        view.update(cx, |view, _| {
            view.review.submission.requested = Some(plan.clone())
        });
        dispatch(cx, handle, &view, FinishEvent::PrepareAgain);
        assert_eq!(
            cx.update(|cx| view.read(cx).review.submission.requested.clone()),
            None,
            "Prepare again in the form drops the prepared request"
        );
    }

    #[gpui_kit::test]
    fn start_another_applies_only_to_the_receipt(cx: &mut TestAppContext) {
        let (_directory, handle, view) = open_window(cx);
        seed(cx, &view);
        let plan = cx
            .update_window(handle, |_, window, cx| {
                view.update(cx, |view, cx| {
                    let summary = view
                        .review
                        .findings
                        .draft()
                        .map(|draft| draft.summary(Destination::Forge).to_owned())
                        .expect("an open draft");
                    view.review.finish.update(cx, |panel, cx| {
                        panel.open(summary, String::new(), window, cx);
                        panel.choose_verdict(Verdict::Comment, None);
                    });
                    let plan = view.plan_submission(cx).expect("the form plans a review");
                    view.review.submission.requested = Some(plan.clone());
                    plan
                })
            })
            .expect("the Proofread window");
        assert!(cx.update(|cx| view.read(cx).review.findings.draft().is_some()));

        dispatch(cx, handle, &view, FinishEvent::StartAnother);
        cx.update(|cx| {
            let view = view.read(cx);
            assert_eq!(view.review.submission.requested.as_ref(), Some(&plan));
            assert_eq!(
                view.review.finish.read(cx).verdict(),
                Some(Verdict::Comment)
            );
            assert!(view.review.finish.read(cx).workflow().is_composing());
        });

        cx.update(|cx| {
            view.update(cx, |view, cx| {
                view.review
                    .finish
                    .update(cx, |panel, _| panel.hold_receipt_for_test());
            })
        });
        dispatch(cx, handle, &view, FinishEvent::StartAnother);
        cx.update(|cx| {
            let view = view.read(cx);
            assert_eq!(view.review.submission.requested, None);
            assert_eq!(view.review.finish.read(cx).verdict(), None);
            assert!(view.review.finish.read(cx).workflow().is_composing());
        });
    }
}
