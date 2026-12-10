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
//!
//! The panel's body is chosen by [`FinishDestination`]: a destination is one
//! arm of [`Proofread::render_finish_panel`]. The GitHub side ends with the
//! publication history (`finish_history.rs`), pushed into the body by
//! [`Proofread::finish_github`]; the handoff's body is
//! [`Proofread::finish_handoff`] (`finish_handoff.rs`).
//!
//! None of this touches coverage: a finding, a summary and a verdict mark no
//! file.

use crate::words::plural;
use proofread_review_discussion::short_revision;
use proofread_ui_findings::words as finding_words;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{IndentInline, InputEvent, OutdentInline, Textarea, TextareaState},
    kbd::Kbd,
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, rems,
};
use proofread_comparison::Side;
use proofread_extensions::{
    ForgeFailureKind, ForgeSubmission, PreparedSubmission, SentReview, SubmitRefusal,
};
use proofread_review::{
    Delivery, Destination, FindingId, Inclusion, Shown, Submission, SubmissionProblem,
    SubmittedPlace, Verdict,
};

use super::finish_history::{HistoryView, Settle, SettleHandler, finish_history};
use super::*;
use crate::publications::Outcome;
use crate::scope::ReviewScope;
use proofread_clock::describe_time;
use proofread_keys::{bound_key, key_cap, key_text};

/// How long the summary must stay still before the request is prepared again.
pub(crate) const SUMMARY_PAUSE: Duration = Duration::from_millis(700);

/// The panel's summary field and the subscription that keeps what is typed.
pub(super) struct FinishPanel {
    summary: Entity<TextareaState>,
    _subscription: Subscription,
    /// The handoff side's outcome and preview fields.
    pub(super) handoff: super::finish_handoff::HandoffPane,
}

/// Where the review being finished goes. The reviewer picks one at the top of
/// the panel and the rest of the panel is about that destination only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FinishDestination {
    /// A review on the pull request's forge.
    #[default]
    GitHub,
    /// A handoff to an agent.
    Handoff,
}

/// What the workspace remembers about finishing a review.
#[derive(Default)]
pub(super) struct SubmissionState {
    /// The panel, while it is open.
    pub(super) panel: Option<FinishPanel>,
    pub(super) destination: FinishDestination,
    /// The reviewer's explicit choice. Nothing is chosen until they choose.
    verdict: Option<Verdict>,
    /// Why the last attempt did not start, in words.
    problem: Option<String>,
    /// The draft whose findings are in a review that was confirmed and is on
    /// its way, so an answer is applied to the draft that sent it and no other.
    in_flight: Option<ReviewScope>,
    /// The review GitHub last accepted from this window, with what it carried.
    pub(super) accepted: Option<SentReview>,
    /// The scrolling body of the panel, so a command can bring the history
    /// section into view.
    pub(super) scroll: ScrollHandle,
    /// Set by the command that shows the history: the next draw scrolls the
    /// panel to that section once.
    pub(super) show_history: Cell<bool>,
    /// Why the accepted review could not be written down, when it could not.
    record_problem: Option<String>,
    /// The reviewer left the panel to connect an account, and is brought back
    /// to it, with the verdict and summary they had, once one is connected.
    pub(super) returning_after_account: bool,
    /// The submission the provider was last asked to prepare. A request is made
    /// again only when what the reviewer has decided differs from it, so a
    /// failure or a pause is never retried in a loop.
    requested: Option<Submission>,
    /// Counts the changes of the summary, so only the last one's pause counts.
    typing: u64,
    /// Whether the summary changed in the last [`SUMMARY_PAUSE`].
    typing_pending: bool,
    /// Whether the prepared request is shown as the provider will receive it.
    raw_open: bool,
    /// Set when a request was not accepted or got no answer: what the attempt
    /// left in the history changes what is ticked, and the request is not
    /// prepared again, and the outcome not hidden, until the reviewer decides
    /// something.
    pub(super) hold: bool,
}

/// One finding as the panel lists it.
struct Row {
    id: FindingId,
    place: String,
    text: String,
    ticked: bool,
    /// What the reviewer must read before this one goes: it is on GitHub
    /// already and was put back in on purpose.
    warning: Option<String>,
    /// The forge has this finding already and it is not in the review: it is
    /// put in only by "Send again…", whose words are these.
    again: Option<String>,
}

/// The findings, grouped by how GitHub receives them.
#[derive(Default)]
struct Groups {
    lines: Vec<Row>,
    body: Vec<Row>,
    /// Findings GitHub already has, each saying when it was sent.
    already: Vec<Row>,
    /// Findings carried by an attempt that may have reached GitHub.
    not_confirmed: Vec<(Row, String)>,
    cannot: Vec<(Row, String)>,
}

/// Where a submission stands in the panel.
enum Stage {
    /// No account is connected: nothing can be prepared.
    NoAccount,
    /// Nothing has been asked of the provider yet.
    Idle,
    /// Reading where the pull request is, or preparing the request.
    Working(&'static str),
    /// The confirmed request is on its way.
    Sending(&'static str),
    /// The request is prepared. `current` is whether it is still what the
    /// reviewer has decided.
    Ready {
        prepared: Box<PreparedSubmission>,
        current: bool,
    },
    /// The pull request moved, preparing failed, or the forge did not accept or
    /// did not answer.
    Outcome(String),
    /// The forge accepted the review.
    Accepted(Box<SentReview>),
}

fn side_words(side: Side) -> &'static str {
    match side {
        Side::Original => "original side",
        Side::Modified => "modified side",
    }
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
        self.review.submission.show_history.set(true);
        cx.notify();
    }

    /// What the history section calls when the reviewer settles a record: the
    /// window applies it at once, inside the click.
    fn settle_handler(&self, cx: &mut Context<Self>) -> SettleHandler {
        let this = cx.weak_entity();
        Rc::new(move |settle, window, cx| {
            this.update(cx, |this, cx| this.settle_by_reviewer(settle, window, cx))
                .ok();
        })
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
                // What is prepared no longer matches what is decided.
                self.review.submission.hold = false;
                self.review.submission.accepted = None;
                self.push_findings(cx);
            }
            Err(why) => self.review.findings.say(why),
        }
        // The button that was pressed is gone: the keyboard stays in the panel.
        self.review.submit_focus.focus(window, cx);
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
        let result = match self.review.findings.inclusion(Destination::Forge, id) {
            Some(Inclusion::In) => self.review.findings.leave_out(Destination::Forge, id),
            Some(Inclusion::LeftOut) => self.review.findings.put_in(Destination::Forge, id),
            _ => return,
        };
        if result.is_ok() {
            self.review.submission.accepted = None;
            self.review.submission.raw_open = false;
            self.review.submission.hold = false;
        }
        cx.notify();
    }

    /// "Send again…": put a finding GitHub already has back into the review, on
    /// purpose. The row then carries the warning that this posts a second copy.
    fn send_again(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        if matches!(
            self.review.findings.inclusion(Destination::Forge, id),
            Some(Inclusion::Delivered(_) | Inclusion::LeftOut)
        ) && self.review.findings.put_in(Destination::Forge, id).is_ok()
        {
            self.review.submission.accepted = None;
            self.review.submission.raw_open = false;
            self.review.submission.hold = false;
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
        if self.review.submission.panel.is_some() {
            // Already open: the keyboard goes to it, on the side asked for.
            self.set_destination(destination, window, cx);
            self.review.submit_focus.focus(window, cx);
            return;
        }
        self.review.findings.clear_notice();
        // A panel opens at its top, wherever it was scrolled to when it closed.
        self.review
            .submission
            .scroll
            .set_offset(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.)));
        self.review.submission.show_history.set(false);
        self.review.submission.accepted = None;
        self.review.submission.record_problem = None;
        self.review.submission.problem = None;
        self.review.submission.requested = None;
        self.review.submission.raw_open = false;
        self.review.submission.typing_pending = false;
        self.review.submission.hold = false;
        self.review.submission.destination = destination;
        // The verdict kept with the draft comes back, unless the provider no
        // longer offers it: none is chosen for the reviewer.
        if self.review.submission.verdict.is_none() {
            let kept = self
                .review
                .findings
                .draft()
                .and_then(|draft| draft.verdict());
            self.review.submission.verdict = kept.filter(|verdict| {
                self.extensions
                    .read(cx)
                    .forge_submit_support()
                    .is_ok_and(|offered| offered.contains(verdict))
            });
        }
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
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Summary of your review (optional)")
                .default_value(summary)
        });
        let subscription = cx.subscribe_in(&input, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let typed = input.read(cx).value().to_string();
                if this.review.findings.set_summary(&typed).is_err() {
                    this.review.submission.problem =
                        Some("This summary is too long to keep or send.".to_owned());
                } else {
                    this.review.submission.problem = None;
                }
                this.summary_changed(cx);
            }
        });
        let handoff = self.new_handoff_pane(window, cx);
        self.review.submission.panel = Some(FinishPanel {
            summary: input,
            _subscription: subscription,
            handoff,
        });
        self.review.submit_focus.focus(window, cx);
        self.advance_handoff(window, cx);
        cx.notify();
    }

    /// The summary changed: the request is prepared again once the reviewer
    /// pauses, and until then it is out of date.
    fn summary_changed(&mut self, cx: &mut Context<Self>) {
        self.review.submission.typing = self.review.submission.typing.wrapping_add(1);
        self.review.submission.typing_pending = true;
        self.review.submission.hold = false;
        let generation = self.review.submission.typing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUMMARY_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.review.submission.typing == generation {
                    this.review.submission.typing_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Choose a verdict.
    pub(super) fn choose_verdict(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        if self.review.submission.panel.is_none()
            || self.review.submission.destination != FinishDestination::GitHub
            || self.sending(cx)
        {
            return;
        }
        let offered = self
            .extensions
            .read(cx)
            .forge_submit_support()
            .is_ok_and(|verdicts| verdicts.contains(&verdict));
        if !offered {
            self.review.submission.problem = Some(format!(
                "{} does not take the verdict {}, so it is not offered. Choose one of the \
                 others.",
                self.opened_provider_title(cx),
                verdict.words()
            ));
            cx.notify();
            return;
        }
        self.review.submission.verdict = Some(verdict);
        self.review.findings.set_verdict(Some(verdict));
        self.review.submission.problem = None;
        self.review.submission.hold = false;
        self.review.submission.accepted = None;
        self.review.submission.raw_open = false;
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
        if self.review.submission.destination == destination {
            return;
        }
        if destination == FinishDestination::GitHub && self.github_unavailable(cx).is_some() {
            return;
        }
        self.review.submission.destination = destination;
        match destination {
            FinishDestination::Handoff => {
                self.clear_handoff_note();
                self.advance_handoff(window, cx);
            }
            FinishDestination::GitHub => self.release_handoff_side(cx),
        }
        cx.notify();
    }

    /// The submission as the draft, the verdict and the pinned revisions say
    /// it, or what stops it.
    fn plan_submission(&self) -> Result<Submission, Vec<String>> {
        let Some(verdict) = self.review.submission.verdict else {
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
        state.panel.is_some()
            && state.destination == FinishDestination::GitHub
            && !state.typing_pending
            && !state.hold
            && !self.sending(cx)
            && self.finish_is_askable(cx)
            && self
                .plan_submission()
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
        if self.review.submission.panel.is_none() || self.sending(cx) {
            return;
        }
        let Ok(submission) = self.plan_submission() else {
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
        let asked = self.extensions.update(cx, |host, cx| {
            host.cancel_forge_submission(cx);
            host.prepare_forge_submission(submission, cx)
        });
        match asked {
            Ok(()) => {
                self.review.submission.problem = None;
                self.review.submission.in_flight = self.review.findings.scope().cloned();
            }
            Err(SubmitRefusal::AccountRequired) => {
                self.review.submission.problem = Some(format!(
                    "A review is posted as your {} account, and none is connected on this \
                     device. Connect one, then the review is prepared. Your summary, verdict \
                     and ticks are kept.",
                    self.opened_provider_title(cx)
                ));
            }
            Err(SubmitRefusal::Unavailable(why)) => self.review.submission.problem = Some(why),
        }
        cx.notify();
    }

    /// Prepare the request again by hand, after it failed or the pull request
    /// moved and was updated.
    fn prepare_again(&mut self, cx: &mut Context<Self>) {
        self.review.submission.requested = None;
        self.review.submission.typing_pending = false;
        self.review.submission.hold = false;
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        cx.notify();
    }

    /// Why the review cannot be sent now, in words, or `None` when it can.
    fn send_blocker(&self, cx: &App) -> Option<String> {
        if self.review.submission.destination != FinishDestination::GitHub {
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
            Stage::Idle => Some(match self.plan_submission() {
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
                Some("This review was sent. Choose a verdict to send another.".to_owned())
            }
        }
    }

    /// Where the submission stands.
    fn stage(&self, cx: &App) -> Stage {
        let state = &self.review.submission;
        if let Some(sent) = &state.accepted {
            return Stage::Accepted(Box::new(sent.clone()));
        }
        let host = self.extensions.read(cx);
        let connected = host
            .forge_opened_address()
            .is_some_and(|(provider, _)| host.forge_account_connected(&provider));
        if !connected {
            return Stage::NoAccount;
        }
        match host.forge_submission() {
            None => Stage::Idle,
            Some(ForgeSubmission::Checking { before_send: true }) => {
                Stage::Sending("Checking that the pull request has not moved before sending.")
            }
            Some(ForgeSubmission::Sending) => Stage::Sending("Sending the review"),
            Some(ForgeSubmission::Checking { .. }) => {
                Stage::Working("Reading where the pull request is now.")
            }
            Some(ForgeSubmission::Preparing) => Stage::Working("Preparing the request."),
            Some(ForgeSubmission::Confirm(prepared)) => {
                let current = !state.typing_pending
                    && self
                        .plan_submission()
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
        if self.review.submission.panel.is_none() || self.send_blocker(cx).is_some() {
            return;
        }
        self.extensions
            .update(cx, |host, cx| host.confirm_forge_submission(cx));
    }

    /// Close the panel. The summary, the verdict and the ticks stay; nothing is
    /// sent.
    pub(super) fn close_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Opened and closed: the reviewer has seen what the update took out of
        // the selection.
        self.review.findings.acknowledge_released();
        self.review.submission.panel = None;
        self.review.submission.typing_pending = false;
        self.review.submission.raw_open = false;
        self.release_handoff_side(cx);
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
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
            gpui_kit::px(0.)
        };
        window.viewport_size().width - taken
            >= HISTORY_MIN_WIDTH.to_pixels(rem)
                + DETAIL_MIN_WIDTH.to_pixels(rem)
                + crate::FINISH_MIN_WIDTH.to_pixels(rem)
    }

    /// Whether the panel is open.
    pub(super) fn finish_is_open(&self) -> bool {
        self.review.submission.panel.is_some()
    }

    /// Why a verdict cannot be chosen by key now, for the palette.
    pub(super) fn finish_is_closed_reason(&self) -> Option<String> {
        (!self.finish_is_open()).then(|| "Open Finish review first.".to_owned())
    }

    /// Why the review cannot be sent by key now, for the palette.
    pub(super) fn send_unavailable(&self, cx: &App) -> Option<String> {
        self.finish_is_closed_reason()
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

    /// Take what the host learned about the review in flight.
    pub(super) fn advance_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.extensions.read(cx).forge_submission();
        // What came of a review that was sent is written down before anything
        // is said about it.
        self.settle_attempt(state.as_ref(), cx);
        let Some(state) = state else {
            return;
        };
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
                    if let Some(panel) = &self.review.submission.panel {
                        panel
                            .summary
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    self.push_findings(cx);
                }
                self.review.submission.in_flight = None;
                self.review.submission.verdict = None;
                self.review.submission.requested = None;
                self.review.submission.typing_pending = false;
                self.review.submission.raw_open = false;
                let words = accepted_words(&sent, &self.opened_provider_title(cx));
                self.review.submission.accepted = Some(*sent);
                if self.review.submission.panel.is_none() {
                    self.review.findings.say(words);
                } else {
                    // The result is read where the reviewer is.
                    self.review.submit_focus.focus(window, cx);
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
                    self.review.submission.hold = true;
                }
                if self.review.submission.panel.is_none() {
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
    fn settle_attempt(&mut self, state: Option<&ForgeSubmission>, cx: &mut Context<Self>) {
        let journal = self.review.findings.ledger().journal().clone();
        if journal.in_flight().is_none() {
            return;
        }
        let outcome = match state {
            Some(ForgeSubmission::Sending) => return,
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
        let Some((key, result)) = journal.settle(outcome) else {
            return;
        };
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
                self.review.submission.record_problem = Some(words.clone());
                self.review.findings.say(words);
            }
        }
        self.push_findings(cx);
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

    /// The panel, or nothing while it is closed.
    pub(super) fn render_finish_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.review.submission.panel.as_ref()?;
        let destination = self.review.submission.destination;
        let theme = cx.theme().clone();
        let (body, foot) = match destination {
            FinishDestination::GitHub => self.finish_github(panel, cx),
            FinishDestination::Handoff => self.finish_handoff(panel, cx),
        };
        let provider = self.opened_provider_title(cx);
        let github_unavailable = self.github_unavailable(cx);
        let choice = |id: &'static str, words: String, chosen: FinishDestination| {
            let on = destination == chosen;
            let unavailable = chosen == FinishDestination::GitHub && github_unavailable.is_some();
            proofread_ui_reader::chosen::chosen(Button::new(id).small(), on, &theme)
                .disabled(unavailable)
                .label(words.clone())
                .accessibility_label(format!(
                    "Destination: {words}, {}",
                    if on {
                        "chosen"
                    } else if unavailable {
                        "not available, the reason is shown below"
                    } else {
                        "not chosen"
                    }
                ))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_destination(chosen, window, cx)
                }))
        };
        Some(
            div()
                .id("proofread-finish")
                .role(Role::Region)
                .test_support()
                .aria_label("Finish review")
                .track_focus(&self.review.submit_focus)
                .tab_stop(true)
                .key_context(crate::FINISH_KEY_CONTEXT)
                .on_action(
                    cx.listener(|this, _: &crate::CloseFinishReview, window, cx| {
                        this.close_submission(window, cx);
                    }),
                )
                .flex()
                .flex_col()
                .size_full()
                .min_w_0()
                .border_l_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .id("proofread-finish-heading")
                                .role(Role::Heading)
                                .test_support()
                                .aria_label("Finish review")
                                .flex_1()
                                .text_size(proofread_theme::TITLE)
                                .font_semibold()
                                .child("Finish review"),
                        )
                        .child(
                            Button::new("proofread-finish-close")
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label(
                                    "Close; the verdict, the summary and the ticks are kept",
                                )
                                .tooltip_with_action(
                                    "Close",
                                    &crate::CloseFinishReview,
                                    Some(crate::FINISH_KEY_CONTEXT),
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.close_submission(window, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .id("proofread-finish-destinations")
                        .role(Role::Group)
                        .test_support()
                        .aria_label("Destination")
                        .flex()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .child(choice(
                            "proofread-finish-destination/github",
                            format!("{provider} review"),
                            FinishDestination::GitHub,
                        ))
                        .child(choice(
                            "proofread-finish-destination/handoff",
                            "Agent handoff".to_owned(),
                            FinishDestination::Handoff,
                        )),
                )
                .children(github_unavailable.as_ref().map(|why| {
                    div()
                        .id("proofread-finish-destination-reason")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(why.clone())
                        .px_3()
                        .pb_2()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(why.clone())
                }))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("proofread-finish-body")
                                .test_support()
                                .size_full()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .min_w_0()
                                .px_3()
                                .pb_2()
                                .overflow_y_scroll()
                                .track_scroll(&self.review.submission.scroll)
                                .children(body),
                        )
                        .vertical_scrollbar(&self.review.submission.scroll),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(foot),
                )
                .into_any_element(),
        )
    }

    /// The GitHub side of the panel: its body, top to bottom, and its foot.
    ///
    /// What the reviewer must act on comes first, so it is never below the fold
    /// of a small window; the findings come last.
    fn finish_github(
        &self,
        panel: &FinishPanel,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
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
        let provider_title = self.opened_provider_title(cx);
        let supported = host.forge_submit_support().unwrap_or_default();
        let stage = self.stage(cx);
        let theme = cx.theme().clone();
        let state = &self.review.submission;
        let verdict = state.verdict;
        let sending = matches!(stage, Stage::Sending(_));
        let prepared_current = match &stage {
            Stage::Ready {
                prepared,
                current: true,
            } => Some(prepared.as_ref()),
            _ => None,
        };
        let head = self
            .review
            .findings
            .scope()
            .map(|scope| scope.head_revision.clone())
            .unwrap_or_default();
        let line = |id: &'static str, text: String, visible: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(text)
                .min_w_0()
                .whitespace_normal()
                .text_base()
                .child(visible)
        };
        let note = |id: &'static str, text: String, alert: bool| {
            div()
                .id(id)
                .role(if alert { Role::Alert } else { Role::Status })
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_size(proofread_theme::SMALL)
                .text_color(if alert {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(text)
        };
        let mut body: Vec<AnyElement> = Vec::new();

        // Which account it is posted as, and which head it is attached to.
        let account = match &stage {
            Stage::Ready { prepared, .. } => prepared.account().map(str::to_owned),
            _ => None,
        };
        let who = account.map_or_else(
            || format!("your {provider_title} account"),
            |login| login.to_owned(),
        );
        body.push(
            line(
                "proofread-finish-account",
                format!("Posted as {who} on {repository} “{title}”, attached to head {head}."),
                format!(
                    "Posted as {who} on {repository} “{title}”, attached to {}.",
                    short_revision(&head)
                ),
            )
            .into_any_element(),
        );
        if matches!(stage, Stage::NoAccount) {
            body.push(
                note(
                    "proofread-finish-no-account",
                    format!(
                        "A review is posted as your {provider_title} account, and none is \
                         connected on this device. Connect one, then the review is prepared. \
                         Your summary, verdict and ticks are kept."
                    ),
                    true,
                )
                .into_any_element(),
            );
            body.push(
                Button::new("proofread-finish-connect")
                    .small()
                    .outline()
                    .label("Connect account…")
                    .accessibility_label(format!("Connect your {provider_title} account"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.connect_from_submission(window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if let Some(problem) = &state.problem {
            body.push(note("proofread-finish-problem", problem.clone(), true).into_any_element());
        }
        // An earlier attempt that may have reached GitHub is said before
        // anything else is sent: the reviewer checks the pull request first.
        let uncertain = self.review.findings.ledger().uncertain();
        if !uncertain.is_empty() {
            let attempts: Vec<String> = uncertain
                .iter()
                .map(|record| proofread_clock::describe_time(record.attempted_at))
                .collect();
            body.push(
                note(
                    "proofread-finish-uncertain",
                    format!(
                        "An earlier attempt to send a review ({}) may have reached \
                         {provider_title}: it is not confirmed. Check the pull request {} \
                         first, then settle it in the publication history below. \
                         Sending again may post a second copy.",
                        attempts.join("; "),
                        uncertain[0].address
                    ),
                    true,
                )
                .into_any_element(),
            );
        }
        if let Some(narrowed) =
            crate::findings::released_words(self.review.findings.released_by_update())
        {
            body.push(
                div()
                    .id("proofread-finish-narrowed")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(narrowed.clone())
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.warning)
                    .min_w_0()
                    .whitespace_normal()
                    .child(narrowed)
                    .into_any_element(),
            );
        }

        // The verdict: three explicit choices, none preselected. A verdict the
        // provider did not declare is shown and unavailable, never hidden.
        let choices = Verdict::ALL.map(|choice| {
            let chosen = verdict == Some(choice);
            let available = supported.contains(&choice);
            let action: Box<dyn gpui_kit::Action> = match choice {
                Verdict::Comment => Box::new(crate::ChooseCommentVerdict),
                Verdict::Approve => Box::new(crate::ChooseApproveVerdict),
                Verdict::RequestChanges => Box::new(crate::ChooseRequestChangesVerdict),
            };
            proofread_ui_reader::chosen::chosen(
                Button::new(ElementId::Name(
                    format!("proofread-finish-verdict/{}", choice.token()).into(),
                ))
                .small(),
                chosen,
                &theme,
            )
            .disabled(!available || sending)
            .label(if available {
                choice.words().to_owned()
            } else {
                format!("{} (not offered)", choice.words())
            })
            .accessibility_label(format!(
                "Verdict: {}, {}",
                choice.words(),
                if chosen {
                    "chosen"
                } else if available {
                    "not chosen"
                } else {
                    "not offered by this provider"
                }
            ))
            .tooltip_with_action(
                match choice {
                    Verdict::Comment => "Comment, no decision",
                    Verdict::Approve => "Approve the change",
                    Verdict::RequestChanges => "Request changes",
                },
                action.as_ref(),
                Some(proofread_ui_reader::WORKSPACE_KEY_CONTEXT),
            )
            .when_some(bound_key(action.as_ref(), cx), |button, key| {
                button.child(
                    div()
                        .id(format!("proofread-finish-verdict-key/{}", choice.token()))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(format!("Key: {}", Kbd::format(&key)))
                        .ml_1()
                        .child(Kbd::new(key)),
                )
            })
            .on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.choose_verdict(choice, cx)),
            )
        });
        let missing: Vec<&str> = Verdict::ALL
            .iter()
            .filter(|choice| !supported.contains(choice))
            .map(|choice| choice.words())
            .collect();
        let verdict_label = match verdict {
            Some(chosen) => format!("Verdict: {}", chosen.words()),
            None => "Verdict: none chosen yet".to_owned(),
        };
        body.push(
            div()
                .id("proofread-finish-verdict-label")
                .role(Role::Label)
                .test_support()
                .aria_label(verdict_label.clone())
                .text_base()
                .font_medium()
                .child(verdict_label)
                .into_any_element(),
        );
        body.push(
            div()
                .id("proofread-finish-verdicts")
                .role(Role::Group)
                .test_support()
                .aria_label("Verdict")
                .flex()
                .flex_wrap()
                .gap_2()
                .children(choices)
                .into_any_element(),
        );
        if !missing.is_empty() {
            body.push(
                note(
                    "proofread-finish-verdicts-unsupported",
                    format!(
                        "{provider_title} does not support {}: not offered, so it cannot be \
                         chosen and then refused.",
                        missing.join(" or ")
                    ),
                    false,
                )
                .into_any_element(),
            );
        }

        // The summary.
        body.push(
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x_2()
                .text_base()
                .font_medium()
                .child("Summary")
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .font_normal()
                        .text_color(theme.muted_foreground)
                        .child("optional when findings are ticked"),
                )
                .into_any_element(),
        );
        // A summary has no use for a tab character, so Tab and Shift+Tab leave
        // the field for the next and the previous control, as in any form.
        body.push(
            div()
                .capture_action(|_: &IndentInline, window, cx| {
                    window.focus_next(cx);
                    cx.stop_propagation();
                })
                .capture_action(|_: &OutdentInline, window, cx| {
                    window.focus_prev(cx);
                    cx.stop_propagation();
                })
                .child(
                    Textarea::new(&panel.summary)
                        .accessibility_id("proofread-finish-summary")
                        .aria_label("Summary of the review")
                        .h(rems(6.)),
                )
                .into_any_element(),
        );

        // The findings, in full, as GitHub receives them.
        let groups = self.finish_groups(prepared_current, cx);
        let ticked = |rows: &[Row]| rows.iter().filter(|row| row.ticked).count();
        let heading = |id: &'static str, words: &str, rows: &[Row]| {
            let all = rows.len();
            let count = ticked(rows);
            let said = if count == all {
                format!("{words} · {all}")
            } else {
                format!("{words} · {count} of {all}")
            };
            div()
                .id(id)
                .role(Role::Heading)
                .test_support()
                .aria_label(said.clone())
                .text_base()
                .font_medium()
                .child(said)
        };
        if groups.lines.is_empty()
            && groups.body.is_empty()
            && groups.already.is_empty()
            && groups.not_confirmed.is_empty()
            && groups.cannot.is_empty()
        {
            body.push(
                note(
                    "proofread-finish-none",
                    "No findings. A verdict can be sent on its own.".to_owned(),
                    false,
                )
                .into_any_element(),
            );
        }
        if !groups.lines.is_empty() {
            body.push(
                heading("proofread-finish-lines", "Comments on lines", &groups.lines)
                    .into_any_element(),
            );
            for row in &groups.lines {
                body.push(self.finish_row(row, None, !sending, cx));
            }
        }
        if !groups.body.is_empty() {
            body.push(
                heading(
                    "proofread-finish-body-group",
                    "Added to the review body",
                    &groups.body,
                )
                .into_any_element(),
            );
            body.push(
                note(
                    "proofread-finish-body-note",
                    format!(
                        "{provider_title} attaches comments to lines only, so a finding on a \
                         file or on the whole change is added to the review body."
                    ),
                    false,
                )
                .into_any_element(),
            );
            for row in &groups.body {
                body.push(self.finish_row(row, None, !sending, cx));
            }
        }
        if !groups.already.is_empty() {
            // Every finding here is on the provider already; which of them were
            // put back on purpose is said by the rows, not by a count.
            let said = format!("Already on {provider_title} · {}", groups.already.len());
            body.push(
                div()
                    .id("proofread-finish-already")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(said.clone())
                    .text_base()
                    .font_medium()
                    .child(said)
                    .into_any_element(),
            );
            for row in &groups.already {
                body.push(self.finish_row(row, None, !sending, cx));
            }
        }
        if !groups.not_confirmed.is_empty() {
            let said = format!("Not confirmed · {}", groups.not_confirmed.len());
            body.push(
                div()
                    .id("proofread-finish-not-confirmed")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(said.clone())
                    .text_base()
                    .font_medium()
                    .child(said)
                    .into_any_element(),
            );
            body.push(
                note(
                    "proofread-finish-not-confirmed-note",
                    format!(
                        "An earlier attempt may have reached {provider_title}. Check the pull \
                         request first, then say what you found in the publication history \
                         below. These are not in the review until you do."
                    ),
                    true,
                )
                .into_any_element(),
            );
            for (row, reason) in &groups.not_confirmed {
                body.push(self.finish_row(row, Some(reason), false, cx));
            }
        }
        if !groups.cannot.is_empty() {
            body.push(
                div()
                    .id("proofread-finish-cannot")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(format!("Cannot be sent · {}", groups.cannot.len()))
                    .text_base()
                    .font_medium()
                    .child(format!("Cannot be sent · {}", groups.cannot.len()))
                    .into_any_element(),
            );
            for (row, reason) in &groups.cannot {
                body.push(self.finish_row(row, Some(reason), false, cx));
            }
        }
        // The prepared request, exactly as it will be sent.
        if state.raw_open
            && let Some(prepared) = prepared_current
        {
            let raw = format!(
                "POST {}{} — {}\n{}",
                prepared.api(),
                prepared.path(),
                prepared.destination(),
                prepared.request_body()
            );
            body.push(
                div()
                    .id("proofread-finish-raw")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(raw.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .px_2()
                    .py_1()
                    .text_size(proofread_theme::SMALL)
                    .child(raw)
                    .into_any_element(),
            );
        }

        // What was sent before, below what is about to be sent.
        let history_at = body.len();
        let provider = self.opened_provider_title(cx);
        let ledger = self.review.findings.ledger();
        body.push(finish_history(
            &HistoryView {
                records: ledger.records(),
                problem: ledger.problem(),
                provider_title: &provider,
            },
            &self.settle_handler(cx),
            cx,
        ));
        if state.show_history.take() {
            state.scroll.scroll_to_item(history_at);
        }

        // The foot: what the request is, why it cannot be sent, or what came of
        // it, and the buttons.
        let blocker = self.send_blocker(cx);
        let mut foot = div().flex().flex_col().gap_2().min_w_0();
        foot = match &stage {
            Stage::Accepted(sent) => {
                let words = accepted_words(sent, &provider_title);
                let record = state
                    .record_problem
                    .clone()
                    .map(|problem| note("proofread-finish-record-problem", problem, true));
                foot.children(record).child(
                    div()
                        .id("proofread-finish-accepted")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(words.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_base()
                        .child(words),
                )
            }
            Stage::Outcome(words) => {
                let paused = matches!(
                    self.extensions.read(cx).forge_submission(),
                    Some(ForgeSubmission::Paused(_))
                );
                foot.child(note("proofread-finish-outcome", words.clone(), true))
                    .children(paused.then(|| {
                        Button::new("proofread-finish-update")
                            .small()
                            .outline()
                            .label("Update review…")
                            .accessibility_label("Update the review to the pull request's new head")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.run_command("update-review", window, cx)
                            }))
                    }))
                    .child(
                        Button::new("proofread-finish-prepare")
                            .small()
                            .outline()
                            .label("Prepare again")
                            .accessibility_label("Prepare the request again; nothing is sent")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.prepare_again(cx)),
                            ),
                    )
            }
            Stage::Working(words) | Stage::Sending(words) => foot.child(super::loading::busy_line(
                "proofread-finish-preparing",
                *words,
                cx,
            )),
            Stage::Ready { current: true, .. } => foot.child(note(
                "proofread-finish-ready",
                format!(
                    "This is what {provider_title} receives. The pull request is still at {}; \
                     nothing is sent yet.",
                    short_revision(&head)
                ),
                false,
            )),
            _ => foot,
        };
        if let Some(why) = &blocker
            && !matches!(stage, Stage::Outcome(_) | Stage::Accepted(_))
        {
            foot = foot.child(note("proofread-finish-blocked", why.clone(), false));
        }

        let count = prepared_current
            .map(|prepared| prepared.submission().findings().len())
            .unwrap_or_else(|| {
                ticked(&groups.lines) + ticked(&groups.body) + ticked(&groups.already)
            });
        let send_label = match verdict {
            None => "Send review".to_owned(),
            Some(chosen) if count == 0 => chosen.words().to_owned(),
            Some(chosen) => format!(
                "{} · {}",
                chosen.words(),
                plural(count, "finding", "findings")
            ),
        };
        let key = key_cap(&crate::SendReview, cx);
        // The row wraps: the three controls and the send button's key are wider
        // than a narrow panel, and a button cut off at the panel's edge cannot
        // be read or pressed.
        foot = foot.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    Button::new("proofread-finish-raw-request")
                        .small()
                        .ghost()
                        .label("Raw request…")
                        .disabled(prepared_current.is_none())
                        .accessibility_label(if prepared_current.is_some() {
                            "Show the prepared request exactly as it will be sent"
                        } else {
                            "Raw request, not available until the request is prepared"
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.review.submission.raw_open = !this.review.submission.raw_open;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(
                    Button::new("proofread-finish-cancel")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .accessibility_label(
                            "Close and keep the verdict, the summary and the ticks",
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.close_submission(window, cx)
                        })),
                )
                .child(
                    Button::new("proofread-finish-send")
                        .small()
                        .primary()
                        .label(send_label.clone())
                        .disabled(blocker.is_some())
                        .tooltip_with_action(
                            format!("Send the review to {provider_title}"),
                            &crate::SendReview,
                            Some(proofread_ui_reader::WORKSPACE_KEY_CONTEXT),
                        )
                        .when_some(key, |button, key| button.child(div().ml_1().child(key)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send_review(cx))),
                ),
        );
        (body, foot.into_any_element())
    }

    /// One finding: its tick, its place and its words in full, and when it
    /// cannot be sent, the reason instead of a tick.
    fn finish_row(
        &self,
        row: &Row,
        reason: Option<&str>,
        tickable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let note = reason.or(row.warning.as_deref());
        let name = match note {
            Some(note) => format!("{}: {} · {note}", row.place, row.text),
            None => format!("{}: {}", row.place, row.text),
        };
        let id = row.id.clone();
        let again_id = row.id.clone();
        div()
            .id(ElementId::Name(
                format!("proofread-finish-finding/{}", row.id.as_str()).into(),
            ))
            .role(Role::ListItem)
            .test_support()
            .aria_label(name)
            .flex()
            .items_start()
            .gap_2()
            .min_w_0()
            .when(reason.is_none() && row.again.is_none(), |this| {
                this.child(
                    Checkbox::new(ElementId::Name(
                        format!("proofread-finish-tick/{}", row.id.as_str()).into(),
                    ))
                    .accessibility_label(format!("Include in the review: {}", row.place))
                    .checked(row.ticked)
                    .disabled(!tickable)
                    .on_click(cx.listener(move |this, _: &bool, _, cx| this.toggle_tick(&id, cx))),
                )
            })
            .children(row.again.as_ref().map(|words| {
                Button::new(ElementId::Name(
                    format!("proofread-finish-again/{}", row.id.as_str()).into(),
                ))
                .xsmall()
                .outline()
                .label("Send again…")
                .accessibility_label(words.clone())
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.send_again(&again_id, cx)),
                )
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(proofread_theme::SMALL)
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(row.place.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_base()
                            .child(row.text.clone()),
                    )
                    .children(note.map(|note| {
                        div()
                            .id(ElementId::Name(
                                format!("proofread-finish-reason/{}", row.id.as_str()).into(),
                            ))
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(proofread_theme::SMALL)
                            .text_color(theme.warning)
                            .child(note.to_owned())
                    })),
            )
            .into_any_element()
    }
}

/// The words that say the provider accepted the review.
fn accepted_words(sent: &SentReview, provider_title: &str) -> String {
    let comments = sent
        .findings()
        .iter()
        .filter(|found| matches!(found.place(), SubmittedPlace::Line { .. }))
        .count();
    let others = sent.findings().len() - comments;
    let link = match (sent.url(), sent.review_id()) {
        (Some(url), _) => format!(" It is at {url}."),
        (None, Some(id)) => format!(" {provider_title} numbered it {id}."),
        (None, None) => String::new(),
    };
    format!(
        "Review submitted to {provider_title} with the verdict {}, attached to head {}: {} on lines and {} \
         in the summary.{link} The private findings are still in your draft, unchanged; the ones \
         that were sent are no longer ticked, so a new review does not send them again. \
         What was sent is kept in the publication history below.",
        sent.verdict().words(),
        sent.commit_id(),
        plural(comments, "comment", "comments"),
        plural(others, "finding", "findings"),
    )
}
