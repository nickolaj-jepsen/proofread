use crate::words::plural;
use proofread_comparison::short_revision;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{InputEvent, TextareaState},
    kbd::Kbd,
    menu::{DropdownMenu as _, PopupMenuItem},
    radio::{Radio, RadioGroup},
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Rems, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use proofread_comparison::Side;
use proofread_extensions::{PreparedSubmission, SentReview};
use proofread_review::{FindingId, SubmittedPlace, Verdict};
use proofread_review_store::SubmissionAttempt;
use proofread_ui_text::{MarkdownField, comment_body};

use super::finish_handoff::{HandoffInputs, HandoffPane, HandoffSide};
use super::finish_history::{HistoryView, Settle, SettleHandler, finish_history};
use proofread_keys::{bound_key, key_cap};

pub(crate) const SUMMARY_PAUSE: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FinishDestination {
    #[default]
    GitHub,
    Handoff,
}

pub(super) enum FinishEvent {
    Destination(FinishDestination),
    Close,
    Connect,
    Verdict(Verdict),
    Summary(String),
    Tick(FindingId),
    SendAgain(FindingId),
    Settle(Settle),
    PrepareAgain,
    UpdateReview,
    Send,
    StartAnother,
    BackToRepository,
    HandoffTick(FindingId),
    HandoffOutcome(String),
    HandoffNextFormat,
    HandoffReadCommits,
    HandoffCopy,
    HandoffSave,
    GoToOpenFinding,
}

/// The panel calls it from outside its own update, so the window may read and
/// update the panel while it applies the event.
pub(super) type FinishIntents = Rc<dyn Fn(FinishEvent, &mut Window, &mut App)>;

#[derive(Default)]
pub(super) struct FinishInputs {
    pub(super) provider_title: String,
    pub(super) github_unavailable: Option<String>,
    pub(super) repository: String,
    pub(super) supported: Vec<Verdict>,
    pub(super) stage: Stage,
    pub(super) head: String,
    pub(super) uncertain: Vec<SubmissionAttempt>,
    pub(super) narrowed: Option<String>,
    pub(super) groups: Groups,
    pub(super) records: Vec<SubmissionAttempt>,
    pub(super) history_problem: Option<String>,
    pub(super) blocker: Option<String>,
    /// The go-to button's label, when the open writing is what holds the send back.
    pub(super) open_writing_button: Option<&'static str>,
    pub(super) paused: bool,
    /// The outcome is the account's doing, so the way to it is offered.
    pub(super) needs_account: bool,
    pub(super) handoff: HandoffInputs,
}

pub(super) struct Editors {
    summary: Entity<TextareaState>,
    _subscription: Subscription,
    pub(super) handoff: HandoffPane,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FinishWorkflow {
    Composing,
    Sent(Box<SentReview>),
    #[cfg(test)]
    HeldReceipt,
}

impl FinishWorkflow {
    pub(super) fn is_composing(&self) -> bool {
        matches!(self, Self::Composing)
    }

    pub(super) fn sent(&self) -> Option<&SentReview> {
        match self {
            Self::Composing => None,
            Self::Sent(sent) => Some(sent),
            #[cfg(test)]
            Self::HeldReceipt => None,
        }
    }
}

pub(super) struct FinishPanel {
    pub(super) open: Option<Editors>,
    destination: FinishDestination,
    verdict: Option<Verdict>,
    problem: Option<String>,
    workflow: FinishWorkflow,
    scroll: ScrollHandle,
    show_history: Cell<bool>,
    history_open: bool,
    show_raw: Cell<bool>,
    record_problem: Option<String>,
    typing: u64,
    typing_pending: bool,
    raw_open: bool,
    /// Set when a request was not accepted or got no answer: what the attempt
    /// left in the history changes what is ticked, and the request is not
    /// prepared again, and the outcome not hidden, until the reviewer decides
    /// something.
    hold: bool,
    focus: FocusHandle,
    pub(super) inputs: FinishInputs,
    intents: FinishIntents,
    pub(super) handoff: HandoffSide,
}

pub(super) struct Row {
    pub(super) id: FindingId,
    pub(super) place: String,
    pub(super) text: String,
    pub(super) ticked: bool,
    pub(super) warning: Option<String>,
    pub(super) again: Option<String>,
}

#[derive(Default)]
pub(super) struct Groups {
    pub(super) lines: Vec<Row>,
    pub(super) body: Vec<Row>,
    pub(super) already: Vec<Row>,
    pub(super) not_confirmed: Vec<(Row, String)>,
    pub(super) cannot: Vec<(Row, String)>,
}

#[derive(Default)]
pub(super) enum Stage {
    NoAccount,
    #[default]
    Idle,
    Working(&'static str),
    Sending(&'static str),
    Ready {
        prepared: Box<PreparedSubmission>,
        current: bool,
    },
    Outcome(String),
    Accepted(Box<SentReview>),
}

pub(super) fn side_words(side: Side) -> &'static str {
    match side {
        Side::Original => "original side",
        Side::Modified => "modified side",
    }
}

impl FinishPanel {
    pub(super) fn new(intents: FinishIntents, cx: &mut Context<Self>) -> Self {
        Self {
            open: None,
            destination: FinishDestination::default(),
            verdict: None,
            problem: None,
            workflow: FinishWorkflow::Composing,
            scroll: ScrollHandle::default(),
            show_history: Cell::new(false),
            history_open: false,
            show_raw: Cell::new(false),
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

    pub(super) fn set_inputs(&mut self, inputs: FinishInputs) {
        self.inputs = inputs;
    }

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

    pub(super) fn workflow(&self) -> &FinishWorkflow {
        &self.workflow
    }

    pub(super) fn typing_pending(&self) -> bool {
        self.typing_pending
    }

    pub(super) fn hold(&self) -> bool {
        self.hold
    }

    pub(super) fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub(super) fn summary(&self) -> Option<&Entity<TextareaState>> {
        self.open.as_ref().map(|open| &open.summary)
    }

    pub(super) fn reset(&mut self, destination: FinishDestination, kept: Option<Verdict>) {
        self.scroll.set_offset(gpui_kit::point(
            gpui_kit::Pixels::ZERO,
            gpui_kit::Pixels::ZERO,
        ));
        self.show_history.set(false);
        self.history_open = false;
        self.show_raw.set(false);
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

    pub(super) fn open(
        &mut self,
        summary: String,
        outcome: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = MarkdownField::state("Summary of your review", summary, window, cx);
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

    pub(super) fn close(&mut self) {
        self.open = None;
        self.typing_pending = false;
        self.raw_open = false;
        self.inputs = FinishInputs::default();
    }

    pub(super) fn set_destination(&mut self, destination: FinishDestination) {
        self.destination = destination;
    }

    pub(super) fn show_history(&mut self) {
        self.history_open = true;
        self.show_history.set(true);
    }

    fn toggle_raw(&mut self) {
        self.raw_open = !self.raw_open;
        self.show_raw.set(self.raw_open);
    }

    pub(super) fn selection_changed(&mut self) {
        self.raw_open = false;
        self.hold = false;
    }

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

    pub(super) fn set_problem(&mut self, problem: Option<String>) {
        self.problem = problem;
    }

    pub(super) fn prepare_again(&mut self) {
        self.typing_pending = false;
        self.hold = false;
    }

    pub(super) fn accept(&mut self, sent: SentReview) {
        self.verdict = None;
        self.problem = None;
        self.typing_pending = false;
        self.raw_open = false;
        self.workflow = FinishWorkflow::Sent(Box::new(sent));
        self.history_open = true;
        self.scroll.set_offset(gpui_kit::point(
            gpui_kit::Pixels::ZERO,
            gpui_kit::Pixels::ZERO,
        ));
    }

    pub(super) fn start_another(&mut self) {
        self.workflow = FinishWorkflow::Composing;
        self.history_open = false;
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

    pub(super) fn hold_outcome(&mut self) {
        self.hold = true;
    }

    pub(super) fn settled(&mut self) {
        self.hold = false;
        self.history_open = true;
    }

    pub(super) fn set_record_problem(&mut self, words: String) {
        self.record_problem = Some(words);
    }

    pub(super) fn on<E: ?Sized + 'static, F: Fn() -> FinishEvent + 'static>(
        &self,
        event: F,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let intents = self.intents.clone();
        move |_: &E, window: &mut Window, cx: &mut App| intents(event(), window, cx)
    }

    fn settle_handler(&self) -> SettleHandler {
        let intents = self.intents.clone();
        Rc::new(move |settle, window, cx| intents(FinishEvent::Settle(settle), window, cx))
    }

    pub(super) fn render_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.open.as_ref()?;
        let destination = self.destination;
        let theme = cx.theme().clone();
        let (body, foot) = match destination {
            FinishDestination::Handoff => self.finish_handoff(&panel.handoff, cx),
            FinishDestination::GitHub => {
                let short = window.viewport_size().height
                    < VERDICT_IN_FOOT_MIN_HEIGHT.to_pixels(window.rem_size());
                self.finish_github(panel, short, cx)
            }
        };
        let provider = self.inputs.provider_title.clone();
        let github_unavailable = self.inputs.github_unavailable.clone();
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
        let destinations = !(destination == FinishDestination::Handoff
            && self.inputs.handoff.local
            && self.inputs.handoff.nothing_to_hand_off());
        const DESTINATIONS: [FinishDestination; 2] =
            [FinishDestination::GitHub, FinishDestination::Handoff];
        let choose_destination = {
            let intents = self.intents.clone();
            move |index: &usize, window: &mut Window, cx: &mut App| {
                if let Some(chosen) = DESTINATIONS.get(*index) {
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
                        .px(proofread_theme::INSET)
                        .py_2()
                        // The tab strip draws the line below itself.
                        .when(!destinations, |header| {
                            header.border_b_1().border_color(theme.border)
                        })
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
                        .children(
                            (destination == FinishDestination::GitHub && accepted.is_none())
                                .then(|| self.more_menu(cx)),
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
                        .child(
                            TabBar::new("proofread-finish-destination-tabs")
                                .underline()
                                .small()
                                .px(proofread_theme::INSET)
                                .selected_index(
                                    DESTINATIONS
                                        .iter()
                                        .position(|at| *at == destination)
                                        .unwrap_or_default(),
                                )
                                .child(
                                    Tab::new()
                                        .label(format!("{provider} review"))
                                        .disabled(github_unavailable.is_some()),
                                )
                                .child(Tab::new().label("Agent handoff"))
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
                                .px(proofread_theme::INSET)
                                .pt_3()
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
                                .gap_4()
                                .min_w_0()
                                .px(proofread_theme::INSET)
                                .py_3()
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
                        .px(proofread_theme::INSET)
                        .py_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(foot),
                )
                .into_any_element(),
        )
    }

    fn more_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let panel = cx.entity();
        let prepared = matches!(self.inputs.stage, Stage::Ready { current: true, .. });
        let label = if self.raw_open && prepared {
            "Hide raw request"
        } else {
            "Show raw request"
        };
        Button::new("proofread-finish-more")
            .small()
            .ghost()
            .icon(IconName::Ellipsis)
            .accessibility_label("More about this review")
            .tooltip("See the request exactly as it will be sent")
            .dropdown_menu(move |menu, _, _| {
                let panel = panel.clone();
                let item = if prepared {
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        panel.update(cx, |panel, cx| {
                            panel.toggle_raw();
                            cx.notify();
                        });
                    })
                } else {
                    PopupMenuItem::new("Show raw request (not prepared yet)").disabled(true)
                };
                menu.item(item)
            })
            .into_any_element()
    }

    fn finish_github(
        &self,
        panel: &Editors,
        short: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement) {
        let inputs = &self.inputs;
        let repository = &inputs.repository;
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
        let accepted = match stage {
            Stage::Accepted(sent) => Some(sent.as_ref()),
            _ => None,
        };
        let line = |id: &'static str, text: String, visible: String| {
            div()
                .id(id)
                .role(Role::Label)
                .aria_label(text)
                .min_w_0()
                .whitespace_normal()
                .text_size(proofread_theme::BODY)
                .child(visible.clone())
                .test_text(visible)
                .test_support()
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
        // Each entry is one section: the body's gap separates them.
        let mut body: Vec<AnyElement> = Vec::new();
        let mut intro: Vec<AnyElement> = Vec::new();

        if accepted.is_none() {
            let account = match &stage {
                Stage::Ready { prepared, .. } => prepared.account().map(str::to_owned),
                _ => None,
            };
            let posts = match account {
                Some(login) => format!("Posts to {repository} as {login}, at"),
                None => format!("Posts to {repository} at"),
            };
            intro.push(
                line(
                    "proofread-finish-account",
                    format!("{posts} {head}"),
                    format!("{posts} {}", short_revision(&head)),
                )
                .into_any_element(),
            );
        }
        if accepted.is_some() {
            let words = accepted_receipt();
            intro.push(
                div()
                    .id("proofread-finish-accepted")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(words)
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(proofread_theme::BODY)
                    .child(words)
                    .into_any_element(),
            );
        }
        if let Some(problem) = &state.record_problem {
            intro.push(
                note("proofread-finish-record-problem", problem.clone(), true).into_any_element(),
            );
        }
        if matches!(stage, Stage::NoAccount) {
            let aria = format!(
                "Not signed in to {provider_title}. Connect an account to prepare the review; \
                 your summary, verdict and ticks are kept."
            );
            intro.push(
                div()
                    .id("proofread-finish-no-account")
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_2()
                    .min_w_0()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .id("proofread-finish-no-account-text")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(aria)
                            .child(format!("Not signed in to {provider_title} \u{b7}")),
                    )
                    .child(
                        Button::new("proofread-finish-connect")
                            .small()
                            .outline()
                            .label("Connect…")
                            .accessibility_label(format!("Connect your {provider_title} account…"))
                            .on_click(self.on(|| FinishEvent::Connect)),
                    )
                    .into_any_element(),
            );
        }
        let uncertain = &inputs.uncertain;
        if !uncertain.is_empty() {
            let attempts: Vec<String> = uncertain
                .iter()
                .map(|record| proofread_clock::describe_time(record.attempted_at))
                .collect();
            intro.push(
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
            intro.push(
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

        body.push(section(intro));

        let mut decision: Vec<AnyElement> = Vec::new();
        if accepted.is_none() {
            let choices = Verdict::ALL.map(|choice| {
                let available = supported.contains(&choice);
                let action: Box<dyn gpui_kit::Action> = match choice {
                    Verdict::Comment => Box::new(crate::ChooseCommentVerdict),
                    Verdict::Approve => Box::new(crate::ChooseApproveVerdict),
                    Verdict::RequestChanges => Box::new(crate::ChooseRequestChangesVerdict),
                };
                let meaning = verdict_meaning(choice);
                let tooltip = if !available {
                    "Not offered by this provider".to_owned()
                } else {
                    match bound_key(action.as_ref(), cx) {
                        Some(key) => format!("{meaning} \u{b7} {}", Kbd::format(&key)),
                        None => meaning.to_owned(),
                    }
                };
                let chosen = verdict == Some(choice);
                let label = if available {
                    choice.words().to_owned()
                } else {
                    format!("{} (not offered)", choice.words())
                };
                let colour = verdict_colour(choice, &theme);
                let row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .child(
                        Icon::new(verdict_icon(choice))
                            .xsmall()
                            .text_color(if chosen {
                                colour
                            } else {
                                theme.muted_foreground
                            }),
                    )
                    .child(
                        // One line tall: a meaning that does not fit wraps
                        // below it and is hidden whole. Both columns have one
                        // width, so the three meanings align and hide together.
                        div()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x_2()
                            .flex_1()
                            .min_w_0()
                            .h(VERDICT_LINE)
                            .line_height(VERDICT_LINE)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(proofread_theme::BODY)
                                    .when(available, |name| name.w(VERDICT_NAME_WIDTH))
                                    .when(chosen, |name| name.font_semibold())
                                    .child(label.clone()),
                            )
                            .when(available, |words| {
                                words.child(
                                    div()
                                        .id(ElementId::Name(
                                            format!(
                                                "proofread-finish-verdict-meaning/{}",
                                                choice.token()
                                            )
                                            .into(),
                                        ))
                                        .test_support()
                                        .flex_1()
                                        .min_w(VERDICT_MEANING_WIDTH)
                                        .text_size(proofread_theme::SMALL)
                                        .text_color(theme.muted_foreground)
                                        .child(meaning),
                                )
                            }),
                    )
                    .children(available.then(|| key_cap(action.as_ref(), cx)).flatten());
                Radio::new(ElementId::Name(
                    format!("proofread-finish-verdict/{}", choice.token()).into(),
                ))
                .small()
                .items_center()
                .w_full()
                .px_2()
                .py_1p5()
                .rounded(theme.radius)
                .map(|radio| {
                    if chosen {
                        radio.bg(verdict_tint(choice, &theme))
                    } else if available && !sending {
                        radio.hover(|row| row.bg(theme.list_hover))
                    } else {
                        radio
                    }
                })
                .accessibility_label(label)
                .aria_description(tooltip.clone())
                .tooltip(tooltip)
                .disabled(!available || sending)
                .child(row)
            });
            let choose_verdict = {
                let intents = self.intents.clone();
                move |index: &usize, window: &mut Window, cx: &mut App| {
                    if let Some(chosen) = Verdict::ALL.get(*index) {
                        intents(FinishEvent::Verdict(*chosen), window, cx);
                    }
                }
            };
            let missing: Vec<&str> = Verdict::ALL
                .iter()
                .filter(|choice| !supported.contains(choice))
                .map(|choice| choice.words())
                .collect();
            let verdict_label = match verdict {
                Some(chosen) => format!("Verdict: {}", chosen.words()),
                None => "Verdict".to_owned(),
            };
            decision.push(
                div()
                    .id("proofread-finish-verdict-label")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(verdict_label.clone())
                    .text_size(proofread_theme::BODY)
                    .font_medium()
                    .child("Verdict")
                    .into_any_element(),
            );
            decision.push(
                proofread_ui_reader::chosen::keeps_keyboard(div().id("proofread-finish-verdicts"))
                    .role(Role::Group)
                    .test_support()
                    .aria_label("Verdict")
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        RadioGroup::new("proofread-finish-verdict-switch")
                            .selected_index(
                                Verdict::ALL
                                    .iter()
                                    .position(|choice| verdict == Some(*choice)),
                            )
                            .flex_none()
                            .gap_0p5()
                            // The rows' own padding hangs in the panel's, so
                            // the marks line up with the headings.
                            .mx_neg_2()
                            .children(choices)
                            .on_click(choose_verdict),
                    )
                    .into_any_element(),
            );
            if !missing.is_empty() {
                decision.push(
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
            if let Some(problem) = &state.problem {
                decision.push(
                    note("proofread-finish-problem", problem.clone(), true).into_any_element(),
                );
            }

            if short {
                body.push(section(std::mem::take(&mut decision)));
            }

            let heading = div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x_2()
                .text_size(proofread_theme::BODY)
                .font_medium()
                .child("Summary")
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .font_normal()
                        .text_color(theme.muted_foreground)
                        .child("optional with findings or an approval"),
                );
            let field = MarkdownField::new(&panel.summary)
                .accessibility_id("proofread-finish-summary")
                .aria_label("Summary of the review")
                .tab_moves_focus();
            body.push(section(vec![
                heading.into_any_element(),
                field.into_any_element(),
            ]));
        }

        let groups = &inputs.groups;
        let ticked = |rows: &[Row]| rows.iter().filter(|row| row.ticked).count();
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
                    .text_size(proofread_theme::BODY)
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
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(
                    heading("proofread-finish-lines", "Comments on lines", &groups.lines)
                        .into_any_element(),
                );
                for row in &groups.lines {
                    rows.push(self.finish_row(row, None, !sending, cx));
                }
                body.push(section(rows));
            }
            if !groups.body.is_empty() {
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(
                    heading(
                        "proofread-finish-body-group",
                        "Added to the review body",
                        &groups.body,
                    )
                    .into_any_element(),
                );
                rows.push(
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
                    rows.push(self.finish_row(row, None, !sending, cx));
                }
                body.push(section(rows));
            }
            if !groups.already.is_empty() {
                let mut rows: Vec<AnyElement> = Vec::new();
                let said = format!("Already on {provider_title} · {}", groups.already.len());
                rows.push(
                    div()
                        .id("proofread-finish-already")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(said.clone())
                        .text_size(proofread_theme::BODY)
                        .font_medium()
                        .child(said)
                        .into_any_element(),
                );
                for row in &groups.already {
                    rows.push(self.finish_row(row, None, !sending, cx));
                }
                body.push(section(rows));
            }
            if !groups.not_confirmed.is_empty() {
                let mut rows: Vec<AnyElement> = Vec::new();
                let said = format!("Not confirmed · {}", groups.not_confirmed.len());
                rows.push(
                    div()
                        .id("proofread-finish-not-confirmed")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(said.clone())
                        .text_size(proofread_theme::BODY)
                        .font_medium()
                        .child(said)
                        .into_any_element(),
                );
                rows.push(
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
                    rows.push(self.finish_row(row, Some(reason), false, cx));
                }
                body.push(section(rows));
            }
            if !groups.cannot.is_empty() {
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(
                    div()
                        .id("proofread-finish-cannot")
                        .role(Role::Heading)
                        .test_support()
                        .aria_label(format!("Cannot be sent · {}", groups.cannot.len()))
                        .text_size(proofread_theme::BODY)
                        .font_medium()
                        .child(format!("Cannot be sent · {}", groups.cannot.len()))
                        .into_any_element(),
                );
                for (row, reason) in &groups.cannot {
                    rows.push(self.finish_row(row, Some(reason), false, cx));
                }
                body.push(section(rows));
            }
        }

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
            if state.show_raw.take() {
                state.scroll.scroll_to_item(body.len());
            }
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
                    .bg(theme.group_box)
                    .px_2()
                    .py_1()
                    .text_size(proofread_theme::SMALL)
                    .child(raw)
                    .into_any_element(),
            );
        }

        let history = HistoryView {
            records: &inputs.records,
            problem: inputs.history_problem.as_deref(),
            provider_title,
            open: state.history_open,
        };
        if history.is_shown() {
            let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
                this.history_open = !this.history_open;
                cx.notify();
            });
            if state.show_history.take() {
                state.scroll.scroll_to_item(body.len());
            }
            body.push(finish_history(&history, &self.settle_handler(), toggle, cx));
        }

        let blocker = &inputs.blocker;
        // The busy line already says why the send waits. A second line would
        // move the verdict buttons under the pointer that chose one.
        let busy_says_it = matches!(stage, Stage::Working(_) | Stage::Sending(_))
            && inputs.open_writing_button.is_none()
            && inputs.history_problem.is_none();
        let status = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .flex_1()
            .min_w(rems(12.));
        let mut status = match &stage {
            Stage::Accepted(_) => status,
            Stage::Outcome(words) => {
                let paused = inputs.paused;
                status
                    .child(note("proofread-finish-outcome", words.clone(), true))
                    .children(paused.then(|| {
                        Button::new("proofread-finish-update")
                            .small()
                            .outline()
                            .label("Update review…")
                            .accessibility_label("Update the review to the pull request's new head")
                            .on_click(self.on(|| FinishEvent::UpdateReview))
                    }))
                    .children(inputs.needs_account.then(|| {
                        Button::new("proofread-finish-account-again")
                            .small()
                            .outline()
                            .label("Connect account…")
                            .accessibility_label(format!("Connect your {provider_title} account…"))
                            .on_click(self.on(|| FinishEvent::Connect))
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
            Stage::Working(words) | Stage::Sending(words) => status.child(
                super::loading::busy_line("proofread-finish-preparing", *words, cx),
            ),
            Stage::Ready { current: true, .. } => status.child(note(
                "proofread-finish-ready",
                "Ready. Nothing is sent yet.".to_owned(),
                false,
            )),
            _ => status,
        };
        if let Some(why) = &blocker
            && !matches!(stage, Stage::Outcome(_) | Stage::Accepted(_))
            && !busy_says_it
        {
            let held = note("proofread-finish-blocked", why.clone(), false);
            status = status.child(if let Some(go_to) = inputs.open_writing_button {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(held)
                    .child(
                        Button::new("proofread-finish-goto-open")
                            .small()
                            .outline()
                            .label(go_to)
                            .on_click(self.on(|| FinishEvent::GoToOpenFinding)),
                    )
                    .into_any_element()
            } else {
                held.into_any_element()
            });
        }

        let foot = div().flex().flex_col().gap_3().min_w_0();

        if let Some(sent) = accepted {
            let url = sent.url().and_then(web_address).map(str::to_owned);
            let foot = foot.child(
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
        let decision = (!decision.is_empty()).then(|| section(decision));
        let foot = foot.children(decision).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_2()
                .child(status)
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
                            .text_size(proofread_theme::BODY)
                            .child(comment_body(
                                ElementId::Name(
                                    format!("proofread-finish-words/{}", row.id.as_str()).into(),
                                ),
                                &row.text,
                            )),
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

/// Only the chosen verdict is drawn in it: before a choice, colour would
/// recommend one.
fn verdict_colour(verdict: Verdict, theme: &Theme) -> Hsla {
    match verdict {
        Verdict::Comment => theme.foreground,
        Verdict::Approve => theme.success,
        Verdict::RequestChanges => theme.warning,
    }
}

fn verdict_tint(verdict: Verdict, theme: &Theme) -> Hsla {
    match verdict {
        // The text colour is much stronger than the status colours.
        Verdict::Comment => theme.foreground.opacity(0.1),
        _ => verdict_colour(verdict, theme).opacity(proofread_theme::REF_TINT),
    }
}

fn verdict_meaning(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Comment => "Feedback without a decision",
        Verdict::Approve => "The change is ready to merge",
        Verdict::RequestChanges => "Must be addressed before merging",
    }
}

/// In a shorter window the verdict scrolls with the body: in the foot it would
/// leave the summary and the findings no room.
const VERDICT_IN_FOOT_MIN_HEIGHT: Rems = proofread_theme::at_base(480.);
const VERDICT_LINE: Rems = proofread_theme::at_base(17.);
const VERDICT_NAME_WIDTH: Rems = proofread_theme::at_base(118.);
const VERDICT_MEANING_WIDTH: Rems = proofread_theme::at_base(190.);

/// The circled marks are the publication history's: sent, not submitted and
/// not confirmed. A plain check would double the radio's own.
fn verdict_icon(verdict: Verdict) -> IconName {
    match verdict {
        Verdict::Comment => IconName::MessageSquare,
        Verdict::Approve => IconName::ThumbsUp,
        Verdict::RequestChanges => IconName::FileDiff,
    }
}

/// One group of the panel's body or foot, its parts closer to each other than
/// to the next group.
pub(super) fn section(parts: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .children(parts)
        .into_any_element()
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

fn sent_verdict(sent: &SentReview) -> &'static str {
    match sent.verdict() {
        Verdict::Comment => "Commented",
        Verdict::Approve => "Approved",
        Verdict::RequestChanges => "Changes requested",
    }
}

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

pub(super) fn accepted_receipt() -> &'static str {
    "Your private findings are kept. See the publication history for exactly what was sent."
}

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
