//! The Finish review panel as its own entity: what it keeps, what it is given,
//! what it draws and what it reports.
//!
//! [`FinishPanel`] holds the panel's own state (the side shown, the verdict,
//! what was said, the summary editor, the scroll, the keyboard focus and what
//! GitHub last accepted from it). The window pushes a [`FinishInputs`] snapshot
//! of everything else it draws (the provider, the findings in their groups,
//! where the submission stands, the publication history) at the start of each
//! frame, and applies what the reviewer asks for, reported as a
//! [`FinishEvent`] through the [`FinishIntents`] handler it supplies, to the
//! private draft and the extension host. The panel holds neither the window
//! nor the host.
//!
//! The window draws the panel by calling [`FinishPanel::render_panel`] where
//! the panel goes, so the element tree, its ids and the focus order are the
//! ones the window drew itself. The handoff side is the panel's too: its state
//! and drawing are in `finish_handoff.rs`, and what it draws that the window
//! holds arrives in [`FinishInputs::handoff`].

use crate::words::plural;
use proofread_comparison::short_revision;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _},
    checkbox::Checkbox,
    input::{IndentInline, InputEvent, OutdentInline, Textarea, TextareaState},
    kbd::Kbd,
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, FocusHandle,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use proofread_comparison::Side;
use proofread_extensions::{PreparedSubmission, SentReview};
use proofread_review::{FindingId, SubmittedPlace, Verdict};
use proofread_review_store::SubmissionAttempt;

use super::finish_handoff::{HandoffInputs, HandoffPane, HandoffSide};
use super::finish_history::{HistoryView, Settle, SettleHandler, finish_history};
use proofread_keys::{bound_key, key_cap};

/// How long the summary must stay still before the request is prepared again.
pub(crate) const SUMMARY_PAUSE: Duration = Duration::from_millis(700);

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

/// What the reviewer asks for in the panel. The window applies each one to
/// the draft, the publication history and the host, inside the click or key
/// that asked, as its own handlers did when it drew the panel itself.
pub(super) enum FinishEvent {
    /// Show the other side of the panel.
    Destination(FinishDestination),
    /// Close the panel; the verdict, the summary and the ticks stay.
    Close,
    /// Connect an account from the panel, which stays where it is.
    Connect,
    /// Choose a verdict.
    Verdict(Verdict),
    /// The summary's text changed to this.
    Summary(String),
    /// Leave a finding out of the review, or put it back.
    Tick(FindingId),
    /// Put a finding the forge has already back into the review, on purpose.
    SendAgain(FindingId),
    /// A record that was not confirmed is on the forge, or is not.
    Settle(Settle),
    /// Prepare the request again by hand.
    PrepareAgain,
    /// Update the review to the pull request's new head.
    UpdateReview,
    /// Send the review.
    Send,
    /// Start another review after the forge accepted the last: the finished
    /// state goes and nothing is chosen for the reviewer.
    StartAnother,
    /// Close the panel and leave the review for the repository it was opened
    /// from.
    BackToRepository,
    /// Leave a finding out of the handoff, or put it back.
    HandoffTick(FindingId),
    /// The requested outcome's text changed to this.
    HandoffOutcome(String),
    /// Use the next handoff format.
    HandoffNextFormat,
    /// Put the previewed handoff on the clipboard, if it can be at this moment.
    HandoffCopy,
    /// Ask where to save the previewed handoff and write it, if it can be at
    /// this moment.
    HandoffSave,
}

/// How the panel reports a [`FinishEvent`]. The window supplies it; the panel
/// calls it from outside its own update, so the window may read and update
/// the panel while it applies the event.
pub(super) type FinishIntents = Rc<dyn Fn(FinishEvent, &mut Window, &mut App)>;

/// What the panel draws that it does not keep itself, pushed by the window at
/// the start of each frame while the panel is open.
#[derive(Default)]
pub(super) struct FinishInputs {
    /// The title of the provider that opened the review.
    pub(super) provider_title: String,
    /// Why a GitHub review cannot be sent from the review on screen.
    pub(super) github_unavailable: Option<String>,
    /// The repository's name and the pull request's title.
    pub(super) repository: String,
    pub(super) title: String,
    /// The verdicts the provider takes.
    pub(super) supported: Vec<Verdict>,
    /// Where the submission stands.
    pub(super) stage: Stage,
    /// The head revision the review is attached to.
    pub(super) head: String,
    /// Earlier attempts that may have reached the forge.
    pub(super) uncertain: Vec<SubmissionAttempt>,
    /// What an update took out of the selection, in words.
    pub(super) narrowed: Option<String>,
    /// The draft's findings, grouped by how GitHub receives them.
    pub(super) groups: Groups,
    /// The publication history's records, oldest first, and why it could not
    /// be read or kept, when it could not.
    pub(super) records: Vec<SubmissionAttempt>,
    pub(super) history_problem: Option<String>,
    /// Why the review cannot be sent now, or `None` when it can.
    pub(super) blocker: Option<String>,
    /// Whether the host paused the submission because the pull request moved.
    pub(super) paused: bool,
    /// What the handoff side draws that the window holds, while that side is
    /// shown.
    pub(super) handoff: HandoffInputs,
}

/// The panel's fields while it is open: the summary and the subscription that
/// reports what is typed, and the handoff side's fields.
pub(super) struct Editors {
    summary: Entity<TextareaState>,
    _subscription: Subscription,
    /// The handoff side's outcome and preview fields.
    pub(super) handoff: HandoffPane,
}

/// What the panel is for right now: the form the reviewer writes, or the
/// receipt of the review the forge accepted. Asked once, before anything that
/// decides what the panel is, so a delayed verdict, tick, summary or history
/// settlement cannot turn the receipt back into a form or the form into one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FinishWorkflow {
    /// The form: a verdict, summary and ticks may change.
    Composing,
    /// The receipt: this review is finished. Only Done, Start another review
    /// and the publication history act on it.
    Sent(Box<SentReview>),
    /// Exercise delayed intents without a live forge. Receipt rendering and
    /// history use an accepted review in the submission integration tests.
    #[cfg(test)]
    HeldReceipt,
}

impl FinishWorkflow {
    /// Whether the reviewer is writing this review.
    pub(super) fn is_composing(&self) -> bool {
        matches!(self, Self::Composing)
    }

    /// The review the forge accepted, while its receipt is shown.
    pub(super) fn sent(&self) -> Option<&SentReview> {
        match self {
            Self::Composing => None,
            Self::Sent(sent) => Some(sent),
            #[cfg(test)]
            Self::HeldReceipt => None,
        }
    }
}

/// The Finish review panel: what it keeps between frames, and between being
/// closed and opened again on the same review.
pub(super) struct FinishPanel {
    /// The editors, while the panel is open.
    pub(super) open: Option<Editors>,
    destination: FinishDestination,
    /// The reviewer's explicit choice. Nothing is chosen until they choose.
    verdict: Option<Verdict>,
    /// Why the last attempt did not start, in words.
    problem: Option<String>,
    /// What the panel is for: its form, or the receipt of the review the forge
    /// last accepted from this window. This is the one value asked before a
    /// verdict, summary, tick or settlement changes anything.
    workflow: FinishWorkflow,
    /// The scrolling body of the panel, so a command can bring the history
    /// section into view.
    scroll: ScrollHandle,
    /// Set by the command that shows the history: the next draw scrolls the
    /// panel to that section once.
    show_history: Cell<bool>,
    /// Why the accepted review could not be written down, when it could not.
    record_problem: Option<String>,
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
    hold: bool,
    /// Keyboard ownership of the panel.
    focus: FocusHandle,
    pub(super) inputs: FinishInputs,
    intents: FinishIntents,
    /// What the handoff side keeps: the last copy or save's words and the
    /// outcome's typing pause.
    pub(super) handoff: HandoffSide,
}

/// One finding as the panel lists it.
pub(super) struct Row {
    pub(super) id: FindingId,
    pub(super) place: String,
    pub(super) text: String,
    pub(super) ticked: bool,
    /// What the reviewer must read before this one goes: it is on GitHub
    /// already and was put back in on purpose.
    pub(super) warning: Option<String>,
    /// The forge has this finding already and it is not in the review: it is
    /// put in only by "Send again…", whose words are these.
    pub(super) again: Option<String>,
}

/// The findings, grouped by how GitHub receives them.
#[derive(Default)]
pub(super) struct Groups {
    pub(super) lines: Vec<Row>,
    pub(super) body: Vec<Row>,
    /// Findings GitHub already has, each saying when it was sent.
    pub(super) already: Vec<Row>,
    /// Findings carried by an attempt that may have reached GitHub.
    pub(super) not_confirmed: Vec<(Row, String)>,
    pub(super) cannot: Vec<(Row, String)>,
}

/// Where a submission stands in the panel.
#[derive(Default)]
pub(super) enum Stage {
    /// No account is connected: nothing can be prepared.
    NoAccount,
    /// Nothing has been asked of the provider yet.
    #[default]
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

pub(super) fn side_words(side: Side) -> &'static str {
    match side {
        Side::Original => "original side",
        Side::Modified => "modified side",
    }
}

impl FinishPanel {
    /// A closed panel that reports through `intents`.
    pub(super) fn new(intents: FinishIntents, cx: &mut Context<Self>) -> Self {
        Self {
            open: None,
            destination: FinishDestination::default(),
            verdict: None,
            problem: None,
            workflow: FinishWorkflow::Composing,
            scroll: ScrollHandle::default(),
            show_history: Cell::new(false),
            record_problem: None,
            typing: 0,
            typing_pending: false,
            raw_open: false,
            hold: false,
            focus: cx.focus_handle().tab_stop(true),
            inputs: FinishInputs::default(),
            intents,
            handoff: HandoffSide::default(),
        }
    }

    /// What the panel draws next, from the window.
    pub(super) fn set_inputs(&mut self, inputs: FinishInputs) {
        self.inputs = inputs;
    }

    /// Whether the panel is open.
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn destination(&self) -> FinishDestination {
        self.destination
    }

    pub(super) fn verdict(&self) -> Option<Verdict> {
        self.verdict
    }

    pub(super) fn accepted(&self) -> Option<&SentReview> {
        self.workflow.sent()
    }

    #[cfg(test)]
    pub(super) fn hold_receipt_for_test(&mut self) {
        self.workflow = FinishWorkflow::HeldReceipt;
    }

    /// What the panel is for right now.
    pub(super) fn workflow(&self) -> &FinishWorkflow {
        &self.workflow
    }

    pub(super) fn typing_pending(&self) -> bool {
        self.typing_pending
    }

    pub(super) fn hold(&self) -> bool {
        self.hold
    }

    /// Keyboard ownership of the panel.
    pub(super) fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The summary field, while the panel is open.
    pub(super) fn summary(&self) -> Option<&Entity<TextareaState>> {
        self.open.as_ref().map(|open| &open.summary)
    }

    /// The panel opens: at its top, with nothing said, on `destination`. The
    /// verdict kept with the draft (`kept`) comes back when none is chosen.
    pub(super) fn reset(&mut self, destination: FinishDestination, kept: Option<Verdict>) {
        // A panel opens at its top, wherever it was scrolled to when it closed.
        self.scroll.set_offset(gpui_kit::point(
            gpui_kit::Pixels::ZERO,
            gpui_kit::Pixels::ZERO,
        ));
        self.show_history.set(false);
        self.workflow = FinishWorkflow::Composing;
        self.record_problem = None;
        self.problem = None;
        self.raw_open = false;
        self.typing_pending = false;
        self.hold = false;
        self.handoff.reset();
        self.destination = destination;
        if self.verdict.is_none() {
            self.verdict = kept;
        }
    }

    /// Make the panel's editors: the summary, holding `summary`, and the
    /// handoff side's fields, the outcome holding `outcome`.
    pub(super) fn open(
        &mut self,
        summary: String,
        outcome: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Summary of your review (optional)")
                .default_value(summary)
        });
        // Reported from outside the panel's update, so the window can keep the
        // text and then tell the panel whether it could.
        let intents = self.intents.clone();
        let subscription =
            window.subscribe(&input, cx, move |input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let typed = input.read(cx).value().to_string();
                    intents(FinishEvent::Summary(typed), window, cx);
                }
            });
        let handoff = HandoffPane::new(outcome, &self.intents, window, cx);
        self.open = Some(Editors {
            summary: input,
            _subscription: subscription,
            handoff,
        });
    }

    /// The panel closes. The summary, the verdict and the ticks stay.
    pub(super) fn close(&mut self) {
        self.open = None;
        self.typing_pending = false;
        self.raw_open = false;
        self.inputs = FinishInputs::default();
    }

    /// Change the side shown.
    pub(super) fn set_destination(&mut self, destination: FinishDestination) {
        self.destination = destination;
    }

    /// Scroll to the history section in the next draw.
    pub(super) fn show_history(&self) {
        self.show_history.set(true);
    }

    /// What is ticked changed: what was prepared is no longer it. The workflow
    /// is untouched: only accepting a review or starting another changes it.
    pub(super) fn selection_changed(&mut self) {
        self.raw_open = false;
        self.hold = false;
    }

    /// Choose `verdict`, unless the provider refuses it (`refusal`, in words).
    /// Returns the verdict the window keeps with the draft.
    pub(super) fn choose_verdict(
        &mut self,
        verdict: Verdict,
        refusal: Option<String>,
    ) -> Option<Verdict> {
        if !self.workflow.is_composing() {
            return None;
        }
        if let Some(refusal) = refusal {
            self.problem = Some(refusal);
            return None;
        }
        self.verdict = Some(verdict);
        self.problem = None;
        self.hold = false;
        self.raw_open = false;
        Some(verdict)
    }

    /// The summary changed, and the window could keep it (`kept`) or not: the
    /// request is prepared again once the reviewer pauses, and until then it
    /// is out of date.
    pub(super) fn summary_changed(&mut self, kept: bool, cx: &mut Context<Self>) {
        if !kept {
            self.problem = Some("This summary is too long to keep or send.".to_owned());
        } else {
            self.problem = None;
        }
        self.typing = self.typing.wrapping_add(1);
        self.typing_pending = true;
        self.hold = false;
        let generation = self.typing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUMMARY_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.typing == generation {
                    this.typing_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Say why the last attempt did not start, or nothing.
    pub(super) fn set_problem(&mut self, problem: Option<String>) {
        self.problem = problem;
    }

    /// The request is prepared again by hand.
    pub(super) fn prepare_again(&mut self) {
        self.typing_pending = false;
        self.hold = false;
    }

    /// The forge accepted `sent`.
    pub(super) fn accept(&mut self, sent: SentReview) {
        self.verdict = None;
        self.problem = None;
        self.typing_pending = false;
        self.raw_open = false;
        self.workflow = FinishWorkflow::Sent(Box::new(sent));
        // The receipt heads the finished panel: show it, wherever the reviewer
        // had scrolled to while they decided.
        self.scroll.set_offset(gpui_kit::point(
            gpui_kit::Pixels::ZERO,
            gpui_kit::Pixels::ZERO,
        ));
    }

    /// Another review is started after this one was sent: the finished state is
    /// cleared, and nothing is chosen for the reviewer, who decides afresh.
    pub(super) fn start_another(&mut self) {
        self.workflow = FinishWorkflow::Composing;
        self.record_problem = None;
        self.problem = None;
        self.raw_open = false;
        self.hold = false;
        self.typing_pending = false;
        self.verdict = None;
        self.scroll.set_offset(gpui_kit::point(
            gpui_kit::Pixels::ZERO,
            gpui_kit::Pixels::ZERO,
        ));
    }

    /// The forge did not accept the request or did not answer.
    pub(super) fn hold_outcome(&mut self) {
        self.hold = true;
    }

    /// The reviewer settled a record: what is prepared no longer matches what
    /// is decided. The workflow is untouched: an older record being settled
    /// cannot turn an active receipt back into a form.
    pub(super) fn settled(&mut self) {
        self.hold = false;
    }

    /// Why the accepted review could not be written down.
    pub(super) fn set_record_problem(&mut self, words: String) {
        self.record_problem = Some(words);
    }

    /// A handler that reports `event` from outside the panel's update.
    pub(super) fn on<E: ?Sized + 'static, F: Fn() -> FinishEvent + 'static>(
        &self,
        event: F,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let intents = self.intents.clone();
        move |_: &E, window: &mut Window, cx: &mut App| intents(event(), window, cx)
    }

    /// What the history section calls when the reviewer settles a record.
    fn settle_handler(&self) -> SettleHandler {
        let intents = self.intents.clone();
        Rc::new(move |settle, window, cx| intents(FinishEvent::Settle(settle), window, cx))
    }

    /// The panel, or nothing while it is closed.
    pub(super) fn render_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.open.as_ref()?;
        let destination = self.destination;
        let theme = cx.theme().clone();
        let (body, foot) = match destination {
            FinishDestination::Handoff => self.finish_handoff(&panel.handoff, cx),
            FinishDestination::GitHub => self.finish_github(panel, cx),
        };
        let provider = self.inputs.provider_title.clone();
        let github_unavailable = self.inputs.github_unavailable.clone();
        // What the panel is now: a review the forge accepted says so where its
        // name was, so a finished review never reads as a form waiting to be
        // filled in. A local review with nothing left to hand off says the
        // same: its coverage is what finishes it.
        let accepted = match (destination, &self.inputs.stage) {
            (FinishDestination::GitHub, Stage::Accepted(sent)) => Some(sent.as_ref()),
            _ => None,
        };
        let heading = match accepted {
            Some(sent) => sent_heading(sent),
            None if destination == FinishDestination::Handoff && self.inputs.handoff.finished() => {
                "Review finished".to_owned()
            }
            None => "Finish review".to_owned(),
        };
        let close_label = if accepted.is_some() {
            "Done: close the panel. What was sent is in the publication history"
        } else {
            "Close; the verdict, the summary and the ticks are kept"
        };
        // A local review with nothing to hand off has one destination and
        // nothing to send: a disabled provider tab and advice to hand findings
        // to an agent would only point at a handoff there is nothing to make.
        let destinations = !(destination == FinishDestination::Handoff
            && self.inputs.handoff.local
            && self.inputs.handoff.nothing_to_hand_off());
        // A destination is named by its words and says for itself whether it
        // is the chosen one; one that cannot be chosen is disabled, and its
        // description points at the reason shown under the switch.
        let choice = |id: &'static str, words: String, chosen: FinishDestination| {
            let unavailable = chosen == FinishDestination::GitHub && github_unavailable.is_some();
            proofread_ui_reader::chosen::option(
                Toggle::new(id).label(words),
                destination == chosen,
                &theme,
            )
            .disabled(unavailable)
            .when(unavailable, |toggle| {
                toggle.tooltip("Not available: the reason is shown below")
            })
        };
        let choose_destination = {
            let intents = self.intents.clone();
            move |checks: &Vec<bool>, window: &mut Window, cx: &mut App| {
                let destinations = [FinishDestination::GitHub, FinishDestination::Handoff];
                if let Some(chosen) =
                    proofread_ui_reader::chosen::pressed(checks).and_then(|at| destinations.get(at))
                {
                    intents(FinishEvent::Destination(*chosen), window, cx);
                }
            }
        };
        Some(
            div()
                .id("proofread-finish")
                .role(Role::Region)
                .test_support()
                .aria_label("Finish review")
                .track_focus(&self.focus)
                .tab_stop(true)
                .key_context(crate::FINISH_KEY_CONTEXT)
                .on_action(self.on::<crate::CloseFinishReview, _>(|| FinishEvent::Close))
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
                                .aria_label(heading.clone())
                                .flex_1()
                                .text_size(proofread_theme::TITLE)
                                .font_semibold()
                                .child(heading.clone()),
                        )
                        .child(
                            Button::new("proofread-finish-close")
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label(close_label)
                                .tooltip_with_action(
                                    "Close",
                                    &crate::CloseFinishReview,
                                    Some(crate::FINISH_KEY_CONTEXT),
                                )
                                .on_click(self.on(|| FinishEvent::Close)),
                        ),
                )
                .when(destinations, |panel| {
                    panel.child(
                        proofread_ui_reader::chosen::keeps_keyboard(
                            div().id("proofread-finish-destinations"),
                        )
                        .role(Role::Group)
                        .test_support()
                        .aria_label("Destination")
                        .flex()
                        .px_3()
                        .py_2()
                        .child(
                            ToggleGroup::new("proofread-finish-destination-switch")
                                .single()
                                .outline()
                                .small()
                                .child(choice(
                                    "proofread-finish-destination/github",
                                    format!("{provider} review"),
                                    FinishDestination::GitHub,
                                ))
                                .child(choice(
                                    "proofread-finish-destination/handoff",
                                    "Agent handoff".to_owned(),
                                    FinishDestination::Handoff,
                                ))
                                .on_click(choose_destination),
                        ),
                    )
                })
                .children(
                    github_unavailable
                        .as_ref()
                        .filter(|_| destinations)
                        .map(|why| {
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
                        }),
                )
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
                                .track_scroll(&self.scroll)
                                .children(body),
                        )
                        .vertical_scrollbar(&self.scroll),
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
        panel: &Editors,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let inputs = &self.inputs;
        let (repository, title) = (&inputs.repository, &inputs.title);
        let provider_title = &inputs.provider_title;
        let supported = &inputs.supported;
        let stage = &inputs.stage;
        let theme = cx.theme().clone();
        let state = self;
        let verdict = state.verdict;
        let sending = matches!(stage, Stage::Sending(_));
        let prepared_current = match &stage {
            Stage::Ready {
                prepared,
                current: true,
            } => Some(prepared.as_ref()),
            _ => None,
        };
        let head = inputs.head.clone();
        // The review the forge accepted: the panel is then a finished state, not
        // a form. The verdict and the summary are cleared when it is accepted,
        // so the form would otherwise read as input that was lost.
        let accepted = match stage {
            Stage::Accepted(sent) => Some(sent.as_ref()),
            _ => None,
        };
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

        // Which account the review is posted as, and which head it is attached
        // to: before it is sent, it says what will happen, never that it has.
        // Once it is sent, the exact head is the publication history's and this
        // line would only repeat it.
        if accepted.is_none() {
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
                    format!(
                        "Will post as {who} on {repository} “{title}”, attached to head {head}."
                    ),
                    format!(
                        "Will post as {who} on {repository} “{title}”, attached to {}.",
                        short_revision(&head)
                    ),
                )
                .into_any_element(),
            );
        }
        // What the forge accepted, where the reviewer's eyes are. It is short on
        // purpose: the record of exactly what was sent is the publication
        // history's, below, and a receipt that repeated it would bury it.
        if accepted.is_some() {
            let words = accepted_receipt();
            body.push(
                div()
                    .id("proofread-finish-accepted")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words)
                    .min_w_0()
                    .whitespace_normal()
                    .text_base()
                    .child(words)
                    .into_any_element(),
            );
        }
        if let Some(problem) = &state.record_problem {
            body.push(
                note("proofread-finish-record-problem", problem.clone(), true).into_any_element(),
            );
        }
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
                    .on_click(self.on(|| FinishEvent::Connect))
                    .into_any_element(),
            );
        }
        if let Some(problem) = &state.problem {
            body.push(note("proofread-finish-problem", problem.clone(), true).into_any_element());
        }
        // An earlier attempt that may have reached GitHub is said before
        // anything else is sent: the reviewer checks the pull request first.
        let uncertain = &inputs.uncertain;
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
        if let Some(narrowed) = inputs.narrowed.clone() {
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

        // The verdict and the summary: what the reviewer decides before the
        // review is sent. A review the forge accepted has neither: its verdict
        // and summary were cleared, and an empty form would read as input lost.
        if accepted.is_none() {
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
                .on_click(self.on(move || FinishEvent::Verdict(choice)))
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
        }

        // The findings, in full, as GitHub receives them.
        let groups = &inputs.groups;
        let ticked = |rows: &[Row]| rows.iter().filter(|row| row.ticked).count();
        // The findings and their ticks are the next review's: a review the forge
        // accepted cannot be changed, only started again. What was sent is in the
        // publication history below, exactly as it was.
        if accepted.is_none() {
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
        body.push(finish_history(
            &HistoryView {
                records: &inputs.records,
                problem: inputs.history_problem.as_deref(),
                provider_title,
            },
            &self.settle_handler(),
            cx,
        ));
        if state.show_history.take() {
            state.scroll.scroll_to_item(history_at);
        }

        // The foot: what the request is, why it cannot be sent, or what came of
        // it, and the buttons.
        let blocker = &inputs.blocker;
        let mut foot = div().flex().flex_col().gap_2().min_w_0();
        foot = match &stage {
            // What the forge accepted is said in the body, above the findings it
            // made. The foot holds only the way out.
            Stage::Accepted(_) => foot,
            Stage::Outcome(words) => {
                let paused = inputs.paused;
                foot.child(note("proofread-finish-outcome", words.clone(), true))
                    .children(paused.then(|| {
                        Button::new("proofread-finish-update")
                            .small()
                            .outline()
                            .label("Update review…")
                            .accessibility_label("Update the review to the pull request's new head")
                            .on_click(self.on(|| FinishEvent::UpdateReview))
                    }))
                    .child(
                        Button::new("proofread-finish-prepare")
                            .small()
                            .outline()
                            .label("Prepare again")
                            .accessibility_label("Prepare the request again; nothing is sent")
                            .on_click(self.on(|| FinishEvent::PrepareAgain)),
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

        // A review the forge accepted ends the panel's work here. Done leaves;
        // the review can be looked at; and a second review is started on
        // purpose, never by choosing a verdict in an empty form.
        if let Some(sent) = accepted {
            let url = sent.url().and_then(web_address).map(str::to_owned);
            foot = foot.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when_some(url, |row, url| {
                        row.child(
                            Button::new("proofread-finish-view-review")
                                .small()
                                .outline()
                                .label("View review")
                                .accessibility_label(format!("Open the sent review: {url}"))
                                .tooltip(url.clone())
                                .on_click(move |_: &ClickEvent, _, cx| cx.open_url(&url)),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("proofread-finish-another")
                            .small()
                            .ghost()
                            .label("Start another review…")
                            .accessibility_label(
                                "Start another review: choose a verdict, a summary and the \
                                 findings it sends",
                            )
                            .on_click(self.on(|| FinishEvent::StartAnother)),
                    )
                    .child(
                        Button::new("proofread-finish-done")
                            .small()
                            .primary()
                            .label("Done")
                            .accessibility_label(
                                "Done: close Finish review. What was sent is kept in the \
                                 publication history",
                            )
                            .on_click(self.on(|| FinishEvent::Close)),
                    ),
            );
            return (body, foot.into_any_element());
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
                            this.raw_open = !this.raw_open;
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
                        .on_click(self.on(|| FinishEvent::Close)),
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
                        .on_click(self.on(|| FinishEvent::Send)),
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
                    .on_click(self.on::<bool, _>(move || FinishEvent::Tick(id.clone()))),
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
                .on_click(self.on(move || FinishEvent::SendAgain(again_id.clone())))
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

/// The review's address, when it is one a browser may be asked to open: an
/// `http` or `https` address with a host and no credential, whitespace or
/// control character in it. A provider supplies the address, so anything else
/// is kept as receipt text and never handed to the platform's URI handlers.
fn web_address(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let plain = !host.is_empty()
        && !url.contains('@')
        && !url.chars().any(|ch| ch.is_control() || ch.is_whitespace());
    plain.then_some(url)
}

/// A verdict as a finished review states it: what happened, not what the
/// reviewer chose. "Approve" is a choice; "Approved" is what was done.
fn sent_verdict(sent: &SentReview) -> &'static str {
    match sent.verdict() {
        Verdict::Comment => "Commented",
        Verdict::Approve => "Approved",
        Verdict::RequestChanges => "Changes requested",
    }
}

/// The panel's heading once the forge accepted the review: what was done and
/// what it carried, so the finished state is read at a glance. A review with
/// nothing attached says it was submitted; it never reads as a review that sent
/// nothing.
pub(super) fn sent_heading(sent: &SentReview) -> String {
    let comments = sent
        .findings()
        .iter()
        .filter(|found| matches!(found.place(), SubmittedPlace::Line { .. }))
        .count();
    let others = sent.findings().len() - comments;
    let carried = match (comments, others) {
        (0, 0) => "review submitted".to_owned(),
        (comments, 0) => plural(comments, "comment", "comments"),
        (0, others) => plural(others, "finding in the summary", "findings in the summary"),
        (comments, others) => format!(
            "{} and {}",
            plural(comments, "comment", "comments"),
            plural(others, "finding in the summary", "findings in the summary")
        ),
    };
    format!("{} · {carried}", sent_verdict(sent))
}

/// What the panel says under a review the forge accepted: what the finished
/// state means, and where the exact record of it is. The publication history
/// holds what was sent, so the receipt does not repeat it.
pub(super) fn accepted_receipt() -> &'static str {
    "Your private findings are kept. See the publication history for exactly what was sent."
}

/// The words that say the provider accepted the review, for a window that is
/// not showing the panel.
pub(super) fn accepted_words(sent: &SentReview, provider_title: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::web_address;

    /// A provider supplies the address of the review it accepted, so only a
    /// plain web address is offered as an action a platform opens: another
    /// scheme stays receipt text and is never handed to a URI handler.
    #[test]
    fn only_a_web_address_is_offered_to_a_browser() {
        for good in [
            "https://github.com/octo/proofread/pull/12#pullrequestreview-1",
            "http://localhost:3000/review/1",
            "https://example.com?review=1",
        ] {
            assert_eq!(web_address(good), Some(good), "{good}");
        }
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:someone@example.com",
            "ssh://git@example.com/repo",
            "https:///nothing",
            "https://",
            "https://user:secret@example.com/review/1",
            "https://example.com/a b",
            "https://example.com/\nsecond line",
            "not an address",
            "",
        ] {
            assert_eq!(web_address(bad), None, "{bad:?}");
        }
    }
}
