//! Finish review: the panel down the right side of the window.
//!
//! The panel is the one place a review ends. For a GitHub review it holds the
//! whole submission: the account and head the review is attached to, the
//! verdict, the summary, the findings as GitHub will receive them, and the
//! button that sends. The diff and the list column stay usable beside it.
//!
//! The extension host prepares and sends; this module is where the reviewer
//! chooses and decides. Everything here is explicit:
//!
//! - Which findings go to GitHub is the reviewer's selection, kept in the
//!   private draft: every finding the forge does not have is ticked, and
//!   unticking one leaves it out of this destination only. A line finding that
//!   has no place in the updated review cannot be ticked.
//! - The verdict is chosen, never defaulted. It is independent of coverage and
//!   of how many findings are ticked: Approve needs no text, and Comment or
//!   Request changes with nothing ticked needs a summary.
//! - What the panel shows is the prepared request. The provider is asked to
//!   prepare it when the verdict or a tick changes and after a pause in typing
//!   the summary, and the groups are drawn from what it prepared. The host reads
//!   where the pull request is when it prepares and again when the reviewer
//!   sends; a moved pull request pauses the submission.
//! - Sending is the confirmation: the button is the panel's primary and its
//!   chord is Ctrl+Shift+Enter. It is unavailable, with the reason beside it,
//!   while there is nothing it could send.
//! - What came of it is said as it is: submitted, not accepted and why, or not
//!   known. A failure keeps the draft, the summary, the verdict and the ticks,
//!   and is never shown as success.
//! - A review the forge accepted is a finished state, not a form: the heading
//!   says what was done, the receipt is one short line pointing at the
//!   publication history that holds the exact record, nothing of it can be
//!   edited, and Done leaves. Another review is started on purpose.
//!
//! The panel is the entity [`FinishPanel`] (`finish_panel.rs`), which keeps
//! its own state and draws itself from what the window pushes into it. This
//! module is the window's side: it opens and closes the panel, pushes
//! [`FinishInputs`], applies each [`FinishEvent`] the panel reports to the
//! draft, the publication history and the host, and follows the submission
//! the host has in flight. The handoff side is the panel's too
//! (`finish_handoff.rs`); what it asks of the draft and the host is the
//! window's (`finish_handoff_window.rs`).
//!
//! None of this touches coverage: a finding, a summary and a verdict mark no
//! file.

use proofread_ui_findings::words as finding_words;
use std::rc::Rc;

use gpui_kit::{App, Window};
use proofread_extensions::{ForgeFailureKind, ForgeSubmission, PreparedSubmission, SubmitRefusal};
use proofread_review::{
    Delivery, Destination, FindingId, Inclusion, Shown, Submission, SubmissionProblem,
    SubmittedPlace, Verdict,
};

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

/// What the window remembers about finishing a review beside the panel's own
/// state: what it asked the host for, and where the reviewer went.
#[derive(Default)]
pub(super) struct SubmissionState {
    /// The draft whose findings are in a review that was confirmed and is on
    /// its way, so an answer is applied to the draft that sent it and no other.
    in_flight: Option<ReviewScope>,
    /// The provider and address the attempt was prepared for. Leaving the
    /// review resets the visit, but not the attempt: its answer still belongs
    /// here only when the host's submission names the same place.
    attempt: Option<(String, String)>,
    /// The reviewer left the panel to connect an account, and is brought back
    /// to it, with the verdict and summary they had, once one is connected.
    pub(super) returning_after_account: bool,
    /// The submission the provider was last asked to prepare. A request is made
    /// again only when what the reviewer has decided differs from it, so a
    /// failure or a pause is never retried in a loop.
    requested: Option<Submission>,
}

/// The panel of a review that has just been put on screen: closed, reporting
/// to this window.
pub(super) fn new_finish_panel(cx: &mut Context<Proofread>) -> (Entity<FinishPanel>, Subscription) {
    let this = cx.weak_entity();
    let intents: FinishIntents = Rc::new(move |event, window, cx| {
        this.update(cx, |this, cx| this.apply_finish_event(event, window, cx))
            .ok();
    });
    let panel = cx.new(|cx| FinishPanel::new(intents, cx));
    // The window draws the panel from its own render: draw it again when the
    // panel changes by itself (a typing pause ending, a save finishing).
    let observer = cx.observe(&panel, |_, _, cx| cx.notify());
    (panel, observer)
}

impl Proofread {
    /// Show the publication history: open the panel on the GitHub review and
    /// scroll it to the history section.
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
        // The history is GitHub's: a branch review has none, so the command
        // says so there instead of opening the handoff side.
        self.open_finish_panel_on(FinishDestination::GitHub, window, cx);
        self.review.finish.read(cx).show_history();
        cx.notify();
    }

    /// Apply what the reviewer asked for in the panel, at once, inside the
    /// click or key that asked, as the window's own handlers did when it drew
    /// the panel itself. The panel is not being updated while this runs.
    fn apply_finish_event(
        &mut self,
        event: FinishEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FinishEvent::Destination(destination) => self.set_destination(destination, window, cx),
            FinishEvent::Close => self.close_submission(window, cx),
            FinishEvent::Connect => self.connect_from_submission(window, cx),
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

    /// Give the keyboard to the panel.
    fn focus_finish(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.review.finish.read(cx).focus_handle().clone();
        focus.focus(window, cx);
    }

    /// The reviewer checked the pull request and says what is there.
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
                    // It is there, so its findings are sent, and are no longer
                    // chosen for a second submission.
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
                // What is prepared no longer matches what is decided. An
                // active receipt is not a form, so settling an older record
                // leaves it as it is.
                if self.review.finish.read(cx).workflow().is_composing() {
                    self.review.finish.update(cx, |panel, _| panel.settled());
                }
                self.push_findings(cx);
            }
            Err(why) => self.review.findings.say(why),
        }
        // The button that was pressed is gone: the keyboard stays in the panel.
        self.focus_finish(window, cx);
        cx.notify();
    }

    /// Whether the review on screen is a pull request, whose forge a review can
    /// be submitted to.
    pub(super) fn is_forge_review(&self) -> bool {
        self.review.branch.is_none() && matches!(self.active, Some(ActiveSource::Forge { .. }))
    }

    /// Whether a finding or a reply is open in its editor.
    ///
    /// Sending waits for it, so nothing the reviewer is still writing is left
    /// out of what is sent without their knowing.
    pub(super) fn writing_is_open(&self) -> bool {
        self.composer_open() || self.discussion_editor_open()
    }

    /// A tick in the panel: leave the finding out of the review, or put it back.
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

    /// "Send again…": put a finding GitHub already has back into the review, on
    /// purpose. The row then carries the warning that this posts a second copy.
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

    /// Open Finish review, or say why there is nothing to finish.
    pub(super) fn open_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        // A review with no GitHub review to send (a local branch, or a provider
        // that takes none) still opens the panel: on the handoff side, with the
        // GitHub side shown disabled and why.
        let destination = if self.github_unavailable(cx).is_some() {
            FinishDestination::Handoff
        } else {
            FinishDestination::GitHub
        };
        self.open_finish_panel_on(destination, window, cx);
    }

    /// Why a GitHub review cannot be sent from the review on screen, or `None`
    /// when it can be.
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

    /// Open the panel on `destination`, or move an open one to it. A history
    /// that cannot be read does not stop it opening: the panel says why nothing
    /// can be sent, and shows the history's problem.
    pub(super) fn open_finish_panel_on(
        &mut self,
        destination: FinishDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.finish_is_open(cx) {
            // Already open: the keyboard goes to it, on the side asked for.
            self.set_destination(destination, window, cx);
            self.focus_finish(window, cx);
            return;
        }
        self.review.findings.clear_notice();
        self.review.findings.settle_hand_again();
        self.review.submission.requested = None;
        // The verdict kept with the draft comes back, unless the provider no
        // longer offers it: none is chosen for the reviewer.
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

    /// Choose a verdict: the panel keeps it, and the draft keeps what the
    /// panel took.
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

    /// Whether the confirmed review is being checked or sent.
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

    /// Choose the destination. Each side keeps its own ticks and its own text;
    /// changing the side changes neither.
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

    /// The submission as the draft, the verdict and the pinned revisions say
    /// it, or what stops it.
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

    /// Whether the panel is waiting to ask the provider to prepare what the
    /// reviewer has decided since it last asked.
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
            && self
                .plan_submission(cx)
                .is_ok_and(|plan| state.requested.as_ref() != Some(&plan))
    }

    /// Whether the provider can be asked to prepare a review at all.
    fn finish_is_askable(&self, cx: &App) -> bool {
        let host = self.extensions.read(cx);
        let Some((provider, _)) = host.forge_opened_address() else {
            return false;
        };
        host.forge_submit_support().is_ok()
            && host.forge_account_connected(&provider)
            && self.review.findings.ledger().problem().is_none()
    }

    /// Ask the provider to prepare the review the panel describes now.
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
        // The attempt, if it is confirmed, is recorded against this review's
        // history, and is settled there whatever is on screen when it ends.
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

    /// Prepare the request again by hand, after it failed or the pull request
    /// moved and was updated. A delayed request on the receipt changes nothing.
    fn prepare_again(&mut self, cx: &mut Context<Self>) {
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

    /// Why the review cannot be sent now, in words, or `None` when it can.
    fn send_blocker(&self, cx: &App) -> Option<String> {
        if self.review.finish.read(cx).destination() != FinishDestination::GitHub {
            return Some("Choose the GitHub review to send one.".to_owned());
        }
        // A history that cannot be read cannot be added to, and a review that
        // cannot be recorded is not sent.
        if let Some(problem) = self.review.findings.ledger().problem() {
            return Some(problem.to_owned());
        }
        if self.writing_is_open() {
            return Some(format!(
                "A finding or a reply is still open. Save it ({}), or close it ({} \
                     keeps what you typed), then finish the review.",
                proofread_keys::save_text(cx),
                proofread_keys::escape_text(cx)
            ));
        }
        match self.stage(cx) {
            Stage::NoAccount => Some(format!(
                "Connect your {} account to send.",
                self.opened_provider_title(cx)
            )),
            Stage::Idle => Some(match self.plan_submission(cx) {
                Err(problems) => problems.join(" "),
                Ok(_) => "The request has not been prepared yet.".to_owned(),
            }),
            Stage::Working(words) => Some(format!("{words} Nothing has been sent.")),
            Stage::Sending(words) => Some(words.to_owned()),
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

    /// Where the submission stands.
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
            Some(_) if !ours => {
                // What the host is preparing or sending belongs to another
                // visit's attempt: this review has asked for nothing. Its
                // history is settled where the answer is read.
                Stage::Idle
            }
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

    /// The reviewer sent: the host reads the head once more and, if the pull
    /// request has not moved, sends the review once.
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

    /// Another review, after this one was sent: the panel shows its form again,
    /// with nothing chosen for the reviewer, and the host prepares what they
    /// decide next. Nothing is sent until they choose and confirm again.
    fn start_another_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only the receipt offers this: a delayed click in the form is not one.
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

    /// Close the panel and leave the review for the repository it was opened
    /// from, as "Back to the repository" does from the history.
    fn leave_for_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.branch.is_none() {
            // A pull request has no repository on screen to go back to; Done
            // stays the way out and says nothing it cannot do.
            self.close_submission(window, cx);
            return;
        }
        self.close_submission(window, cx);
        self.back_to_repository(window, cx);
    }

    /// Close the panel. The summary, the verdict and the ticks stay; nothing is
    /// sent.
    pub(super) fn close_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Opened and closed: the reviewer has seen what the update took out of
        // the selection.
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

    /// Whether the window is wide enough for the panel beside the list column
    /// and the diff at its own minimum: the panel takes room from the diff's
    /// comfortable width, and gives the whole window back to it when even that
    /// does not fit.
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

    /// Whether the panel is open.
    pub(super) fn finish_is_open(&self, cx: &App) -> bool {
        self.review.finish.read(cx).is_open()
    }

    /// Why a verdict cannot be chosen by key now, for the palette.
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

    /// Why the review cannot be sent by key now, for the palette.
    pub(super) fn send_unavailable(&self, cx: &App) -> Option<String> {
        self.finish_is_closed_reason(cx)
            .or_else(|| self.send_blocker(cx))
    }

    /// Open the account dialog from the panel, which stays where it is.
    fn connect_from_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self
            .extensions
            .read(cx)
            .forge_opened_address()
            .map(|(provider, _)| provider);
        if let Some(provider) = provider {
            self.review.submission.returning_after_account = true;
            self.open_account_dialog(provider, window, cx);
        }
    }

    /// Whether the host's submission, at `address`, is the attempt this visit
    /// prepared: the same review, provider and address. Leaving a review resets
    /// the visit but not the attempt, so a new visit must not take another
    /// one's answer for its own.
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

    /// Take what the host learned about the review in flight.
    pub(super) fn advance_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (state, address) = {
            let host = self.extensions.read(cx);
            (host.forge_submission(), host.forge_submission_address())
        };
        // Whether the attempt in flight belongs to the review this visit shows.
        // Leaving that review resets its submission state but not the journal,
        // so an answer must still settle there without being spoken on whatever
        // review is on screen now.
        let ours = self.attempt_is_ours(address.as_ref());
        // What came of a review that was sent is written down before anything
        // is said about it.
        self.settle_attempt(state.as_ref(), ours, cx);
        let Some(state) = state else {
            return;
        };
        if !ours {
            // The answer belongs to another visit's attempt. Its history was
            // settled above; nothing of it may reach this review's panel, draft
            // or notice. A terminal answer is forgotten here so it is not read
            // again on every notification.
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
                    // The private originals stay as they are; only the choice of
                    // them for this review is released, so a second submission
                    // does not send them again by default.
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
                    // The result is read where the reviewer is.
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
                    // The panel was closed while the review was on its way: say
                    // what came of it where the reviewer is looking.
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

    /// Settle the attempt this process sent, in the history it was written to.
    ///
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
            Some(ForgeSubmission::NotSubmitted { why }) => Outcome::NotSubmitted(why.clone()),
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

    /// What came of a submission that did not end in one, in words, with what
    /// the reviewer can do next.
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
                let next = match failure.kind() {
                    ForgeFailureKind::AccountRequired | ForgeFailureKind::AccountRejected => {
                        format!(
                            " Connect the account again ({}).",
                            key_text(&crate::OpenPullRequest, cx).unwrap_or_default()
                        )
                    }
                    _ => String::new(),
                };
                format!(
                    "The request could not be prepared, and nothing was sent. {}{next} Your \
                     summary, verdict and ticks are kept.",
                    failure.message()
                )
            }
            ForgeSubmission::NotSubmitted { why } => format!(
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

    /// The findings of the draft, grouped by how GitHub receives them. A ticked
    /// finding is read from the prepared request when there is one that is
    /// current, so the groups are what will be sent.
    fn finish_groups(&self, prepared: Option<&PreparedSubmission>, cx: &App) -> Groups {
        let mut groups = Groups::default();
        let Some(draft) = self.review.findings.draft() else {
            return groups;
        };
        let provider = self.opened_provider_title(cx);
        for finding in draft.findings() {
            let id = finding.id().clone();
            let Some(state) = self.review.findings.inclusion(Destination::Forge, &id) else {
                continue;
            };
            let warning = (state == Inclusion::In)
                .then(|| self.review.findings.standing(&id).resend_warning())
                .flatten();
            let row = |ticked| Row {
                id: id.clone(),
                place: finding_words::place(finding),
                text: finding.text().to_owned(),
                ticked,
                warning: warning.clone(),
                again: None,
            };
            let standing = self.review.findings.standing(&id);
            // A finding GitHub has stays in its own group, ticked or not: the
            // reviewer who put it back on purpose still sees that it is a copy.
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

    /// The panel, or nothing while it is closed. The panel draws itself where
    /// the window puts it.
    pub(super) fn render_finish_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.review
            .finish
            .update(cx, |panel, cx| panel.render_panel(cx))
    }

    /// Push what the panel draws, while it is open. The window calls this at
    /// the start of each frame, so a frame drawn right after a click or a host
    /// change shows what the window holds now.
    pub(super) fn push_finish_inputs(&self, cx: &mut Context<Self>) {
        if !self.finish_is_open(cx) {
            return;
        }
        let inputs = self.finish_inputs(cx);
        self.review
            .finish
            .update(cx, |panel, _| panel.set_inputs(inputs));
    }

    /// What the panel draws that the window holds: the provider, the draft's
    /// findings in their groups, where the submission stands and the history.
    fn finish_inputs(&self, cx: &App) -> FinishInputs {
        let host = self.extensions.read(cx);
        let (repository, title) = host
            .forge_reviews()
            .and_then(|reviews| {
                reviews.reviews().first().map(|review| {
                    (
                        super::review_header::forge_review_name(review.metadata()),
                        review.metadata().title().to_owned(),
                    )
                })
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
            title,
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
            blocker: self.send_blocker(cx),
            paused: matches!(host.forge_submission(), Some(ForgeSubmission::Paused(_))),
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

    /// The production window on empty extension sources, with the temporary
    /// directories it reads from kept alive for the whole test.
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

    /// A draft with one finding, so a tick or "Send again" has something to
    /// change if a handler lets it.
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

    /// A receipt is not a form: intents a frame queued before the forge
    /// accepted the review are not applied when they arrive after it. The same
    /// intents are applied while the reviewer is writing, so the test cannot
    /// pass by never reaching the handlers.
    #[gpui_kit::test]
    fn a_delayed_edit_changes_nothing_while_the_receipt_is_shown(cx: &mut TestAppContext) {
        let (_directory, handle, view) = open_window(cx);
        let finding = seed(cx, &view);

        // The panel is open on the form, and the request it would send is the
        // one the receipt will supersede.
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
                    // A "Send again" or a tick would change this finding.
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
                // Hold the receipt's edit policy while the delayed events arrive.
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

        // The handlers are real: the same intents do change the form while
        // the reviewer is composing.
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

    /// "Start another review" belongs to the receipt it ends: a delayed click
    /// while the reviewer is writing does not clear their form.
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

        // While composing, the delayed click changes neither the prepared
        // request nor the chosen verdict.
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

        // The receipt offers it: there it starts a fresh form.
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
