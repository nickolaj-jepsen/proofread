//! Submitting the selected findings and a verdict as a review on GitHub.
//!
//! The extension host prepares and sends; this module is where the reviewer
//! chooses and decides. Everything here is explicit:
//!
//! - Which findings go to GitHub is the reviewer's selection, kept in the
//!   private draft. A new finding is not selected. A line finding that has no
//!   place in the updated review cannot be selected.
//! - The verdict is chosen, never defaulted. It is independent of coverage and
//!   of how many findings are selected: Approve needs no text, and Comment or
//!   Request changes with nothing selected needs a summary.
//! - Nothing is sent until the reviewer has read the preview, which is drawn
//!   from the prepared request itself, and confirmed. The host reads where the
//!   pull request is now before the preview is offered and again when it is
//!   confirmed; a moved pull request pauses the submission.
//! - What came of it is said as it is: submitted, not published and why, or not
//!   known. A failure keeps the draft, the summary, the verdict and the
//!   selection, and is never shown as success.
//!
//! None of this touches coverage: a finding, a summary and a verdict mark no
//! file.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dialog::Dialog,
    input::{InputEvent, Textarea, TextareaState},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, rems,
};
use proofread_extensions::{
    ForgeFailureKind, ForgeSubmission, PreparedSubmission, SentReview, SubmitRefusal,
};
use proofread_review::{
    Destination, FindingId, Inclusion, Side, Submission, SubmissionProblem, SubmittedPlace, Verdict,
};

use super::*;
use crate::findings::ReviewScope;
use crate::publications::Outcome;

/// The submission dialog: the summary field, and the review it belongs to.
pub(super) struct SubmissionDialog {
    summary: Entity<TextareaState>,
    scope: ReviewScope,
    _subscription: Subscription,
}

/// What the workspace remembers about submitting a review.
#[derive(Default)]
pub(super) struct SubmissionState {
    pub(super) dialog: Option<SubmissionDialog>,
    /// The reviewer's explicit choice. Nothing is chosen until they choose.
    verdict: Option<Verdict>,
    /// Why the last attempt did not start, in words.
    problem: Option<String>,
    /// The draft whose findings are in a review that was confirmed and is on
    /// its way, so an answer is applied to the draft that sent it and no other.
    in_flight: Option<ReviewScope>,
    /// The review GitHub last accepted from this window, with what it carried.
    pub(super) accepted: Option<SentReview>,
    /// Which stage of a submission the keyboard was last handed over for, so a
    /// stage takes the keyboard once and not on every change after it.
    focused_for: u8,
    /// Whether the publication history is open.
    pub(super) history_open: bool,
    /// Why the accepted review could not be written down, when it could not.
    record_problem: Option<String>,
    /// The reviewer left the dialog to connect an account, and is taken back to
    /// it, with the verdict and summary they had, once one is connected.
    pub(super) returning_after_account: bool,
}

/// Where the preview says a finding on a file goes.
fn file_note(title: &str, path: &str) -> String {
    format!(
        "{title} reviews have no file-level comments; this is sent in the summary, naming the \
         file {path}."
    )
}

fn plural(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

fn side_words(side: Side) -> &'static str {
    match side {
        Side::Original => "original side",
        Side::Modified => "modified side",
    }
}

impl Proofread {
    /// Whether the review on screen is a pull request, whose forge a review can
    /// be submitted to.
    pub(super) fn is_forge_review(&self) -> bool {
        self.review.branch.is_none() && matches!(self.active, Some(ActiveSource::Forge { .. }))
    }

    /// How many findings are in the forge's selection.
    pub(super) fn selected_for_github(&self) -> usize {
        self.review.findings.selected(Destination::Forge).len()
    }

    /// Leave a finding out of the forge review, or put it back. A finding the
    /// forge already has, or may, is put in only on purpose.
    pub(super) fn toggle_selection(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let provider = self.opened_provider_title(cx);
        let Some(state) = self.review.findings.inclusion(Destination::Forge, id) else {
            return;
        };
        let result = match state {
            Inclusion::In => self.review.findings.leave_out(Destination::Forge, id),
            Inclusion::Unplaced => Err(proofread_review::DraftError::Unplaced),
            Inclusion::LeftOut | Inclusion::Delivered(_) => {
                self.review.findings.put_in(Destination::Forge, id)
            }
        };
        match result {
            Ok(()) => {
                if self.review.findings.notice().is_none() {
                    let warning = matches!(state, Inclusion::Delivered(_))
                        .then(|| self.review.findings.standing(id).resend_warning())
                        .flatten();
                    self.review.findings.say(match (state, warning) {
                        (Inclusion::In, _) => {
                            format!("Left out of the {provider} review.")
                        }
                        (_, Some(warning)) => format!(
                            "Selected again, on purpose. {warning} Nothing is sent until you \
                             submit and confirm."
                        ),
                        _ => format!(
                            "Back in the {provider} review. Nothing is sent until you submit \
                             and confirm."
                        ),
                    });
                }
            }
            Err(_) => self.review.findings.say(
                "This finding cannot be sent to GitHub: its line was not found in the updated \
                 review. Place it on a line, keep it as it is, or remove it.",
            ),
        }
        cx.notify();
    }

    /// Open the submission dialog, or say why there is nothing to submit to.
    pub(super) fn open_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        let say = |this: &mut Self, words: &str, cx: &mut Context<Self>| {
            this.review.findings.say(words);
            cx.notify();
        };
        if self.review.branch.is_some() {
            return say(
                self,
                "A local branch review has no pull request to submit to. Your findings stay \
                 private.",
                cx,
            );
        }
        if !self.is_forge_review() || self.review.findings.draft().is_none() {
            return say(
                self,
                "Open a pull request first: a review is submitted to the pull request on screen.",
                cx,
            );
        }
        if let Err(why) = self.extensions.read(cx).forge_submit_support() {
            return say(self, &why, cx);
        }
        // A history that cannot be read cannot be added to, and a review that
        // cannot be recorded is not sent.
        if let Some(problem) = self.review.findings.ledger().problem() {
            let problem = problem.to_owned();
            return say(self, &problem, cx);
        }
        if self.review.finding_editor.is_some() || self.discussion_editor_open() {
            return say(
                self,
                "A finding or a reply is still open in its editor. Save it (Ctrl+Enter) or \
                 cancel it first; nothing is lost either way.",
                cx,
            );
        }
        let Some(scope) = self.review.findings.scope().cloned() else {
            return;
        };
        self.review.findings.clear_notice();
        self.review.submission.accepted = None;
        self.review.submission.record_problem = None;
        self.review.submission.problem = None;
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
                .placeholder("A summary of your review (optional when findings are selected)")
                .default_value(summary)
        });
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| match event {
                    // Ctrl+Enter asks to review the submission; plain Enter is a new
                    // line, and neither sends anything.
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => this.review_submission(window, cx),
                    InputEvent::Change => {
                        let typed = input.read(cx).value().to_string();
                        if this.review.findings.set_summary(&typed).is_err() {
                            this.review.submission.problem =
                                Some("This summary is too long to keep or send.".to_owned());
                        } else {
                            this.review.submission.problem = None;
                        }
                        window.refresh();
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let focus = input.read(cx).focus_handle(cx);
        self.review.submission.dialog = Some(SubmissionDialog {
            summary: input,
            scope,
            _subscription: subscription,
        });
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_submission(view, dialog, cx))
        });
        focus.focus(window, cx);
        cx.notify();
    }

    /// Choose a verdict.
    fn choose_verdict(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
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
        self.review.submission.problem = None;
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

    /// Ask for the review to be prepared, so the reviewer can read it before
    /// anything is sent.
    fn review_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.review.submission.dialog else {
            return;
        };
        // What is in the box is what is kept and sent.
        let typed = dialog.summary.read(cx).value().to_string();
        if self.review.findings.set_summary(&typed).is_err() {
            self.review.submission.problem =
                Some("This summary is too long to keep or send.".to_owned());
            window.refresh();
            cx.notify();
            return;
        }
        let submission = match self.plan_submission() {
            Ok(submission) => submission,
            Err(problems) => {
                self.review.submission.problem = Some(problems.join(" "));
                window.refresh();
                cx.notify();
                return;
            }
        };
        // The attempt, if it is confirmed, is recorded against this review's
        // history, and is settled there whatever is on screen when it ends.
        if let Some(scope) = self.review.findings.scope() {
            self.review
                .findings
                .ledger()
                .journal()
                .aim(scope.key.clone());
        }
        let asked = self
            .extensions
            .update(cx, |host, cx| host.prepare_forge_submission(submission, cx));
        match asked {
            Ok(()) => {
                self.review.submission.problem = None;
                self.review.submission.in_flight = self.review.findings.scope().cloned();
            }
            Err(SubmitRefusal::AccountRequired) => {
                self.review.submission.problem = Some(format!(
                    "A review is posted as your {} account, and none is connected on this \
                     device. Connect one, then review the submission again. Your summary, \
                     verdict and selection are kept.",
                    self.opened_provider_title(cx)
                ));
            }
            Err(SubmitRefusal::Unavailable(why)) => self.review.submission.problem = Some(why),
        }
        window.refresh();
        cx.notify();
    }

    /// Go back from the preview to the form, sending nothing.
    fn back_to_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        if let Some(dialog) = &self.review.submission.dialog {
            dialog.summary.read(cx).focus_handle(cx).focus(window, cx);
        }
        window.refresh();
        cx.notify();
    }

    /// The reviewer confirmed: the host reads the head once more and, if the
    /// pull request has not moved, sends the review once.
    fn send_review(&mut self, cx: &mut Context<Self>) {
        self.extensions
            .update(cx, |host, cx| host.confirm_forge_submission(cx));
    }

    /// Close the dialog. The summary, the verdict and the selection stay;
    /// nothing is sent.
    pub(super) fn close_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Opened and closed: the reviewer has seen what the update took out of
        // the selection.
        self.review.findings.acknowledge_released();
        self.review.submission.dialog = None;
        window.close_dialog(cx);
        self.extensions
            .update(cx, |host, cx| host.cancel_forge_submission(cx));
        self.detail_focus.focus(window, cx);
        cx.notify();
    }

    /// Open the account dialog from the submission, which is closed first.
    fn connect_from_submission(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self
            .extensions
            .read(cx)
            .forge_opened_address()
            .map(|(provider, _)| provider);
        self.close_submission(window, cx);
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
        let stage = match state {
            ForgeSubmission::Confirm(_) => 1,
            ForgeSubmission::Checking { .. }
            | ForgeSubmission::Preparing
            | ForgeSubmission::Sending => 2,
            _ => 3,
        };
        if stage != self.review.submission.focused_for {
            self.review.submission.focused_for = stage;
            if let Some(dialog) = &self.review.submission.dialog {
                match stage {
                    // The preview owns the keyboard, so Ctrl+Shift+Enter
                    // submits and Escape closes.
                    1 => self.review.submit_focus.focus(window, cx),
                    // What came of it takes the keyboard back to the form.
                    3 => dialog.summary.read(cx).focus_handle(cx).focus(window, cx),
                    _ => {}
                }
            }
        }
        match state {
            ForgeSubmission::Confirm(_) => {}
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
                    if let Some(dialog) = &self.review.submission.dialog {
                        dialog
                            .summary
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    self.push_findings(cx);
                }
                self.review.submission.in_flight = None;
                self.review.submission.verdict = None;
                self.review.submission.focused_for = 0;
                if self.review.submission.dialog.is_some() {
                    // The result is read where the reviewer is, and Escape or
                    // Close ends it.
                    self.review.submit_focus.focus(window, cx);
                }
                let words = accepted_words(&sent, &self.opened_provider_title(cx));
                self.review.submission.accepted = Some(*sent);
                if self.review.submission.dialog.is_none() {
                    self.review.findings.say(words);
                }
                self.extensions
                    .update(cx, |host, cx| host.cancel_forge_submission(cx));
            }
            ForgeSubmission::NotSubmitted { .. }
            | ForgeSubmission::Unknown { .. }
            | ForgeSubmission::Paused(_)
            | ForgeSubmission::Failed(_) => {
                if self.review.submission.dialog.is_none() {
                    // The dialog was closed while the review was on its way:
                    // say what came of it where the reviewer is looking.
                    if let Some(words) = self.outcome_words(&state, cx) {
                        self.review.findings.say(words);
                    }
                    self.extensions
                        .update(cx, |host, cx| host.cancel_forge_submission(cx));
                }
            }
            ForgeSubmission::Checking { .. }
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
                     Update the review (Ctrl+Shift+U), then submit again; your summary, verdict \
                     and selection are kept.",
                    changed.join("; ")
                )
            }
            ForgeSubmission::Failed(failure) => {
                let next = match failure.kind() {
                    ForgeFailureKind::AccountRequired | ForgeFailureKind::AccountRejected => {
                        " Connect the account again (Ctrl+Shift+P)."
                    }
                    _ => "",
                };
                format!(
                    "The review was not prepared, and nothing was sent. {}{next} Your summary, \
                     verdict and selection are kept.",
                    failure.message()
                )
            }
            ForgeSubmission::NotSubmitted { why } => format!(
                "The review was not submitted and nothing was published. {why} Your summary, \
                 verdict and selection are kept. It is recorded as not submitted in the \
                 publication history (Ctrl+Alt+H)."
            ),
            ForgeSubmission::Unknown { why } => {
                let check = address
                    .map(|url| format!(" Check the pull request before trying again: {url}."))
                    .unwrap_or_default();
                format!(
                    "{why}{check} Proofread does not send it again by itself. Your summary, \
                     verdict and selection are kept. It is recorded as not confirmed in the \
                     publication history (Ctrl+Alt+H), where you can settle it after checking."
                )
            }
            _ => return None,
        })
    }

    /// The submission dialog: the form, the preview that replaces it once the
    /// review is prepared, and what came of it.
    fn render_submission(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let Some(open) = &self.review.submission.dialog else {
            return dialog;
        };
        let owner = open.summary.entity_id();
        let host = self.extensions.read(cx);
        let state = host.forge_submission();
        let (repository, title) = host
            .forge_reviews()
            .and_then(|reviews| {
                reviews.reviews().first().map(|review| {
                    (
                        review.metadata().id().as_str().to_owned(),
                        review.metadata().title().to_owned(),
                    )
                })
            })
            .unwrap_or_default();
        let provider_title = host
            .forge_opened_address()
            .and_then(|(provider, _)| {
                host.forge_providers()
                    .into_iter()
                    .find(|entry| entry.id() == provider)
            })
            .map_or_else(
                || "the provider".to_owned(),
                |entry| entry.title().to_owned(),
            );
        let theme = cx.theme();
        let mut content = div()
            .id("proofread-submission")
            .test_support()
            .key_context(crate::SUBMISSION_KEY_CONTEXT)
            .on_action({
                let this = this.clone();
                move |_: &crate::ChooseCommentVerdict, _, cx| {
                    this.update(cx, |view, cx| view.choose_verdict(Verdict::Comment, cx));
                }
            })
            .on_action({
                let this = this.clone();
                move |_: &crate::ChooseApproveVerdict, _, cx| {
                    this.update(cx, |view, cx| view.choose_verdict(Verdict::Approve, cx));
                }
            })
            .on_action({
                let this = this.clone();
                move |_: &crate::ChooseRequestChangesVerdict, _, cx| {
                    this.update(cx, |view, cx| {
                        view.choose_verdict(Verdict::RequestChanges, cx)
                    });
                }
            })
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0();
        let close = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |view, cx| view.close_submission(window, cx));
            }
        };
        let (dialog_title, footer) = if let Some(sent) = &self.review.submission.accepted {
            content = content.child(self.render_accepted(sent, cx));
            (
                format!("Review submitted to {provider_title}"),
                gpui_kit::base::h_flex().justify_end().gap_2().child(
                    Button::new("proofread-submission-done")
                        .small()
                        .outline()
                        .label("Close")
                        .accessibility_label("Close; the review is submitted")
                        .on_click(close),
                ),
            )
        } else {
            match &state {
                Some(ForgeSubmission::Confirm(prepared)) => {
                    content = content.child(self.render_preview(
                        this.clone(),
                        prepared,
                        &repository,
                        &title,
                        cx,
                    ));
                    (
                        format!("Submit this review to {provider_title}?"),
                        gpui_kit::base::h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("proofread-submission-back")
                                    .small()
                                    .ghost()
                                    .label("Back to editing")
                                    .accessibility_label(
                                        "Go back to editing the review; nothing is sent",
                                    )
                                    .on_click({
                                        let this = this.clone();
                                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                            this.update(cx, |view, cx| {
                                                view.back_to_submission(window, cx)
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new("proofread-submission-send")
                                    .small()
                                    .outline()
                                    .label(format!(
                                        "Submit {} to {provider_title}",
                                        prepared.verdict().words()
                                    ))
                                    .accessibility_label(format!(
                                        "Submit this review to {provider_title} with the verdict \
                                         {}. Ctrl+Shift+Enter",
                                        prepared.verdict().words()
                                    ))
                                    .on_click({
                                        let this = this.clone();
                                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                            this.update(cx, |view, cx| view.send_review(cx));
                                        }
                                    }),
                            ),
                    )
                }
                Some(
                    ForgeSubmission::Checking { .. }
                    | ForgeSubmission::Preparing
                    | ForgeSubmission::Sending,
                ) => {
                    let sending = matches!(state, Some(ForgeSubmission::Sending));
                    let words = match &state {
                        Some(ForgeSubmission::Sending) => format!(
                            "Submitting the review to {provider_title}… do not close the window."
                        ),
                        Some(ForgeSubmission::Checking {
                            before_send: true, ..
                        }) => "Checking that the pull request has not moved before submitting. \
                             Nothing has been sent yet."
                            .to_owned(),
                        Some(ForgeSubmission::Checking { .. }) => format!(
                            "Checking where the pull request is now on {provider_title}. Nothing \
                             has been sent."
                        ),
                        _ => format!(
                            "Preparing the review with {provider_title}. Nothing has been sent."
                        ),
                    };
                    content = content.child(
                        div()
                            .id("proofread-submission-working")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(words.clone())
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(words),
                    );
                    (
                        format!("Submit a review to {provider_title}"),
                        gpui_kit::base::h_flex().justify_end().gap_2().child(
                            Button::new("proofread-submission-cancel")
                                .small()
                                .ghost()
                                .label("Close")
                                .disabled(sending)
                                .on_click(close),
                        ),
                    )
                }
                _ => {
                    content = content.child(self.render_submission_form(
                        this.clone(),
                        &repository,
                        &title,
                        &provider_title,
                        state.as_ref(),
                        cx,
                    ));
                    let ready = self.plan_submission().is_ok();
                    (
                        format!("Submit a review to {provider_title}"),
                        gpui_kit::base::h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("proofread-submission-cancel")
                                    .small()
                                    .ghost()
                                    .label("Close")
                                    .accessibility_label(
                                        "Close and keep the summary, the verdict and the selection",
                                    )
                                    .on_click(close),
                            )
                            .child(
                                Button::new("proofread-submission-review")
                                    .small()
                                    .outline()
                                    .label("Review submission…")
                                    .disabled(!ready)
                                    .accessibility_label(if ready {
                                        format!(
                                            "Review this submission before sending it to \
                                             {provider_title}"
                                        )
                                    } else {
                                        "Review submission, not available yet; the reason is \
                                         shown above"
                                            .to_owned()
                                    })
                                    .on_click({
                                        let this = this.clone();
                                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                            this.update(cx, |view, cx| {
                                                view.review_submission(window, cx)
                                            });
                                        }
                                    }),
                            ),
                    )
                }
            }
        };
        dialog
            .title(dialog_title)
            .child(
                div()
                    .max_h(rems(30.))
                    .overflow_y_scrollbar()
                    .min_w_0()
                    .child(content),
            )
            .footer(footer)
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    if view
                        .review
                        .submission
                        .dialog
                        .as_ref()
                        .is_some_and(|open| open.summary.entity_id() == owner)
                    {
                        view.review.findings.acknowledge_released();
                        view.review.submission.dialog = None;
                        view.extensions
                            .update(cx, |host, cx| host.cancel_forge_submission(cx));
                    }
                    view.complete_deferred_close(cx);
                });
            })
    }

    /// The form: where the review goes, why it cannot go on or what the last
    /// attempt said, the verdict, the summary, and what is selected.
    ///
    /// What the reviewer must act on comes first, so it is never below the
    /// fold of a small window; the list of what is selected comes last.
    fn render_submission_form(
        &self,
        this: Entity<Proofread>,
        repository: &str,
        title: &str,
        provider_title: &str,
        state: Option<&ForgeSubmission>,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme();
        let mut content = div().flex().flex_col().gap_2().min_w_0();
        let Some(open) = &self.review.submission.dialog else {
            return content.into_any_element();
        };
        let scope = &open.scope;
        let verdict = self.review.submission.verdict;
        let line = |id: &'static str, text: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .child(text)
        };
        let selected: Vec<_> = self.review.findings.selected(Destination::Forge);

        content = content
            .child(line(
                "proofread-submission-destination",
                format!("Review on {provider_title}: {repository} “{title}”"),
            ))
            .child(line(
                "proofread-submission-revision",
                format!(
                    "Revision: comments are attached to head {} (base {})",
                    scope.head_revision, scope.base_revision
                ),
            ));

        // Why it cannot be reviewed yet, or what the last attempt said.
        let blocked = self.plan_submission().err();
        let outcome = state.and_then(|state| self.outcome_words(state, cx));
        let mut alerts: Vec<(&'static str, String, bool)> = Vec::new();
        if let Some(problem) = &self.review.submission.problem {
            alerts.push(("proofread-submission-problem", problem.clone(), true));
        }
        if let Some(outcome) = outcome {
            alerts.push(("proofread-submission-outcome", outcome, true));
        }
        if let Some(blocked) = blocked {
            alerts.push(("proofread-submission-blocked", blocked.join(" "), false));
        }
        // An earlier attempt that may have reached GitHub is said before
        // anything else is sent: the reviewer checks the pull request first.
        let uncertain = self.review.findings.ledger().uncertain();
        if !uncertain.is_empty() {
            let attempts: Vec<String> = uncertain
                .iter()
                .map(|record| crate::coverage::describe_time(record.attempted_at))
                .collect();
            alerts.push((
                "proofread-submission-uncertain",
                format!(
                    "An earlier attempt to submit a review ({}) may have reached {provider_title}: \
                     it is not confirmed. Check the pull request {} first, then settle it in the \
                     publication history (Ctrl+Alt+H, which closes this). Sending again may post \
                     a second copy.",
                    attempts.join("; "),
                    uncertain[0].address
                ),
                true,
            ));
        }
        for (id, text, alert) in alerts {
            content = content.child(
                div()
                    .id(id)
                    .role(if alert { Role::Alert } else { Role::Status })
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(if alert {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(text),
            );
        }
        if self
            .review
            .submission
            .problem
            .as_deref()
            .is_some_and(|text| text.contains("none is connected"))
        {
            content = content.child(
                Button::new("proofread-submission-connect")
                    .small()
                    .outline()
                    .label("Connect account…")
                    .accessibility_label(format!("Connect your {provider_title} account"))
                    .on_click({
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            this.update(cx, |view, cx| view.connect_from_submission(window, cx));
                        }
                    }),
            );
        }

        // The verdict: three explicit choices, none preselected. A verdict the
        // provider did not declare is shown and unavailable, never hidden.
        let supported = self
            .extensions
            .read(cx)
            .forge_submit_support()
            .unwrap_or_default();
        let choices = Verdict::ALL.map(|choice| {
            let chosen = verdict == Some(choice);
            let available = supported.contains(&choice);
            Button::new(ElementId::Name(
                format!("proofread-submission-verdict/{}", choice.token()).into(),
            ))
            .small()
            .outline()
            .selected(chosen)
            .disabled(!available)
            .label(if chosen {
                format!("{} (chosen)", choice.words())
            } else if available {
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
            .tooltip(match choice {
                Verdict::Comment => "Comment, no decision. Ctrl+Alt+1",
                Verdict::Approve => "Approve the change. Ctrl+Alt+2",
                Verdict::RequestChanges => "Request changes. Ctrl+Alt+3",
            })
            .on_click({
                let this = this.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    this.update(cx, |view, cx| view.choose_verdict(choice, cx));
                }
            })
        });
        let missing: Vec<&str> = Verdict::ALL
            .iter()
            .filter(|choice| !supported.contains(choice))
            .map(|choice| choice.words())
            .collect();
        let unsupported_verdicts = (!missing.is_empty()).then(|| {
            format!(
                "{provider_title} does not support {}: not offered, so it cannot be chosen \
                 and then refused.",
                missing.join(" or ")
            )
        });
        let verdict_label = match verdict {
            Some(chosen) => format!("Verdict: {}", chosen.words()),
            None => "Verdict: none chosen yet".to_owned(),
        };
        content = content
            .child(
                div()
                    .id("proofread-submission-verdict-label")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(verdict_label.clone())
                    .text_sm()
                    .font_medium()
                    .child(verdict_label),
            )
            .child(
                div()
                    .id("proofread-submission-verdicts")
                    .role(Role::Group)
                    .test_support()
                    .aria_label("Verdict")
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(choices),
            )
            .children(unsupported_verdicts.map(|words| {
                div()
                    .id("proofread-submission-verdicts-unsupported")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(words)
            }))
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Your verdict is your decision: it does not depend on which files are marked \
                 reviewed or how many findings are selected. Ctrl+Alt+1 Comment · Ctrl+Alt+2 \
                 Approve · Ctrl+Alt+3 Request changes, from anywhere in this dialog.",
            ))
            .child(div().text_sm().font_medium().child("Summary"))
            .child(
                Textarea::new(&open.summary)
                    .accessibility_id("proofread-submission-summary")
                    .aria_label("Summary of the review")
                    .h(rems(6.)),
            );

        // Which findings are selected.
        let selected_label = if selected.is_empty() {
            "No findings selected. A verdict can be submitted on its own.".to_owned()
        } else {
            format!(
                "{} selected for {provider_title}:",
                plural(selected.len(), "finding", "findings")
            )
        };
        if let Some(narrowed) =
            crate::findings::released_words(self.review.findings.released_by_update())
        {
            content = content.child(
                div()
                    .id("proofread-submission-narrowed")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(narrowed.clone())
                    .text_sm()
                    .text_color(theme.warning)
                    .min_w_0()
                    .whitespace_normal()
                    .child(narrowed),
            );
        }
        content = content.child(
            div()
                .id("proofread-submission-selected")
                .role(Role::Label)
                .test_support()
                .aria_label(selected_label.clone())
                .text_sm()
                .font_medium()
                .child(selected_label),
        );
        for finding in &selected {
            let mut words = format!(
                "{}: {}",
                crate::findings::place(finding),
                crate::discussion::first_words(finding.text(), 80)
            );
            let again = self.review.findings.standing(finding.id()).resend_warning();
            if let Some(again) = &again {
                words = format!("{words} · {again}");
            }
            content = content.child(
                div()
                    .id(ElementId::Name(
                        format!("proofread-submission-finding/{}", finding.id().as_str()).into(),
                    ))
                    .role(Role::ListItem)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .px_2()
                    .text_xs()
                    .text_color(if again.is_some() {
                        theme.warning
                    } else {
                        theme.muted_foreground
                    })
                    .child(words),
            );
        }
        content
            .child(div().text_xs().text_color(theme.muted_foreground).child(format!(
                "Nothing is sent until you have read the preview and confirmed it. Only the \
                 findings selected for {provider_title} are in it; the rest of your private \
                 draft stays on this device. Ctrl+Enter reviews the submission · Esc closes and \
                 keeps everything"
            )))
            .into_any_element()
    }

    /// What the reviewer reads before the review is sent: where it goes, as
    /// which account, at which revision, with which verdict, and every word.
    ///
    /// All of it is read from the prepared request, so the preview and what is
    /// sent cannot differ.
    fn render_preview(
        &self,
        view: Entity<Proofread>,
        prepared: &PreparedSubmission,
        repository: &str,
        title: &str,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let provider = prepared.provider_title().to_owned();
        let line = |id: &'static str, text: String| {
            div()
                .id(id)
                .role(Role::Label)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .child(text)
        };
        let boxed = |id: ElementId, label: String, text: String| {
            div()
                .min_w_0()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .child(
                    div()
                        .id(id)
                        .role(Role::Label)
                        .test_support()
                        .aria_label(label)
                        .min_w_0()
                        .whitespace_normal()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .child(text),
                )
        };
        let account = match prepared.account() {
            Some(login) => format!("Submitted as: {login} (the account connected on this device)"),
            None => "Submitted as: the account connected on this device".to_owned(),
        };
        let verdict = prepared.verdict();
        let mut preview = div()
            .id("proofread-submission-confirmation")
            .role(Role::Group)
            .test_support()
            .aria_label("Confirm the review before it is submitted")
            .track_focus(&self.review.submit_focus)
            .tab_stop(true)
            .key_context(crate::SUBMIT_CONFIRM_KEY_CONTEXT)
            .on_action(move |_: &crate::SendReview, _, cx| {
                view.update(cx, |view, cx| view.send_review(cx));
            })
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Nothing has been sent yet. Submitting is public to the pull request's \
                         participants. Ctrl+Shift+Enter submits · Esc closes and keeps your draft.",
            ))
            .child(line(
                "proofread-submission-confirm-destination",
                format!("Submitting to {provider}: {repository} “{title}”"),
            ))
            .child(line("proofread-submission-confirm-account", account))
            .child(line(
                "proofread-submission-confirm-revision",
                format!(
                    "Revision: comments are attached to head {} · base {}",
                    prepared.commit_id(),
                    prepared.base()
                ),
            ))
            .child(line(
                "proofread-submission-confirm-verdict",
                format!("Verdict: {}", verdict.words()),
            ))
            .child(line(
                "proofread-submission-confirm-request",
                format!(
                    "Request: POST {}{} — {}",
                    prepared.api(),
                    prepared.path(),
                    prepared.destination()
                ),
            ));
        // The review's body, exactly as it is sent.
        preview = preview.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("The review's summary, exactly as sent:"),
        );
        preview = if prepared.body().is_empty() {
            preview.child(line(
                "proofread-submission-confirm-body",
                "No summary: the review carries only its verdict and comments.".to_owned(),
            ))
        } else {
            preview.child(boxed(
                ElementId::Name("proofread-submission-confirm-body".into()),
                prepared.body().to_owned(),
                prepared.body().to_owned(),
            ))
        };
        // Findings that GitHub has no way to place on a file.
        for found in prepared.submission().findings() {
            if let SubmittedPlace::File { path } = found.place() {
                let note = file_note(&provider, path);
                preview = preview.child(
                    div()
                        .id(ElementId::Name(
                            format!("proofread-submission-confirm-note/{}", found.id().as_str())
                                .into(),
                        ))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(note.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(note),
                );
            }
        }
        // A finding that was sent before, or may have been, is said plainly: a
        // second submission posts a second copy.
        for found in prepared.submission().findings() {
            let Some(again) = self.review.findings.standing(found.id()).resend_warning() else {
                continue;
            };
            let words = format!(
                "{}: {again}",
                crate::discussion::first_words(found.text(), 60)
            );
            preview = preview.child(
                div()
                    .id(ElementId::Name(
                        format!("proofread-submission-confirm-again/{}", found.id().as_str())
                            .into(),
                    ))
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(words),
            );
        }
        // Each comment on a line, exactly as sent.
        let comments = prepared.comments();
        preview = preview.child(
            div()
                .id("proofread-submission-confirm-comments")
                .role(Role::Label)
                .test_support()
                .aria_label(if comments.is_empty() {
                    "No comments on lines.".to_owned()
                } else {
                    format!(
                        "{}:",
                        plural(comments.len(), "comment on a line", "comments on lines")
                    )
                })
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(if comments.is_empty() {
                    "No comments on lines.".to_owned()
                } else {
                    format!(
                        "{}, exactly as sent:",
                        plural(comments.len(), "comment on a line", "comments on lines")
                    )
                }),
        );
        for (index, comment) in comments.iter().enumerate() {
            let mut place = format!(
                "{} · line {} · {}",
                comment.path(),
                comment.line(),
                side_words(comment.side())
            );
            if let Some(from) = comment.moved_from() {
                place.push_str(&format!(" · moved from line {from}"));
            }
            preview = preview.child(
                div()
                    .id(ElementId::Name(
                        format!("proofread-submission-confirm-comment/{index}").into(),
                    ))
                    .role(Role::ListItem)
                    .test_support()
                    .aria_label(format!("{place}: {}", comment.body()))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(place),
                    )
                    .child(boxed(
                        ElementId::Name(
                            format!("proofread-submission-confirm-comment-text/{index}").into(),
                        ),
                        comment.body().to_owned(),
                        comment.body().to_owned(),
                    )),
            );
        }
        preview.into_any_element()
    }

    /// What the provider accepted.
    fn render_accepted(&self, sent: &SentReview, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let words = accepted_words(sent, &self.opened_provider_title(cx));
        let problem = self
            .review
            .submission
            .record_problem
            .clone()
            .map(|problem| {
                div()
                    .id("proofread-submission-record-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(problem)
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .children(problem)
            .child(
                div()
                    .id("proofread-submission-accepted")
                    .track_focus(&self.review.submit_focus)
                    .tab_stop(true)
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words.clone())
                    .min_w_0()
                    .whitespace_normal()
                    .text_sm()
                    .text_color(theme.foreground)
                    .child(words),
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
         that were sent are no longer selected, so a new submission does not send them again. \
         What was sent is kept in the publication history (Ctrl+Alt+H).",
        sent.verdict().words(),
        sent.commit_id(),
        plural(comments, "comment", "comments"),
        plural(others, "finding", "findings"),
    )
}
