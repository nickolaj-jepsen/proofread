use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};

use std::rc::Rc;

use crate::publications::{StateSymbol, state_symbol, state_words};
use proofread_clock::describe_time;
use proofread_review_store::{By, Place, State, SubmissionAttempt};

pub(super) struct HistoryView<'a> {
    pub(super) records: &'a [SubmissionAttempt],
    pub(super) problem: Option<&'a str>,
    pub(super) provider_title: &'a str,
    pub(super) open: bool,
}

impl HistoryView<'_> {
    /// An empty history is drawn only when the reviewer asked for it.
    pub(super) fn is_shown(&self) -> bool {
        self.open || self.problem.is_some() || !self.records.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settle {
    pub(super) id: String,
    pub(super) on_forge: bool,
}

pub(super) type SettleHandler = Rc<dyn Fn(Settle, &mut Window, &mut App)>;

pub(super) fn finish_history(
    view: &HistoryView<'_>,
    settle: &SettleHandler,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let line = |id: &'static str, text: String, alert: bool| {
        div()
            .id(id)
            .role(if alert { Role::Alert } else { Role::Label })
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
    let heading = format!("Publication history · {}", view.records.len());
    let mut section = div()
        .id("proofread-finish-history")
        .role(Role::Group)
        .test_support()
        .aria_label("Publication history")
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .pt_4()
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .id("proofread-finish-history-heading")
                .role(Role::Heading)
                .test_support()
                .aria_label(heading.clone())
                .text_size(proofread_theme::BODY)
                .font_medium()
                .map(|this| {
                    if view.records.is_empty() {
                        return this.child(heading);
                    }
                    this.flex().child(
                        Button::new("proofread-finish-history-toggle")
                            .small()
                            .ghost()
                            .px_1()
                            .icon(if view.open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label(heading)
                            .accessibility_label(if view.open {
                                "Hide the publication history"
                            } else {
                                "Show the publication history"
                            })
                            .aria_expanded(view.open)
                            .on_click(toggle),
                    )
                }),
        );
    if view.records.is_empty() && view.problem.is_none() {
        let note = history_note(view.provider_title);
        section = section.child(
            div()
                .id("proofread-finish-history-empty")
                .role(Role::Status)
                .test_support()
                .aria_label(format!("Nothing sent yet. {note}"))
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(note.clone()).build(window, cx)
                })
                .child("Nothing sent yet."),
        );
    } else if view.open {
        section = section.child(line(
            "proofread-finish-history-note",
            history_note(view.provider_title),
            false,
        ));
    }
    if let Some(problem) = view.problem {
        section = section.child(line(
            "proofread-finish-history-problem",
            problem.to_owned(),
            true,
        ));
    }
    // An attempt that is not confirmed waits for the reviewer's answer, so
    // it is drawn even while the history is closed.
    let drawn = |record: &&SubmissionAttempt| view.open || record.is_uncertain();
    for record in view.records.iter().rev().filter(drawn) {
        section = section.child(render_record(record, settle, cx));
    }
    section.into_any_element()
}

fn render_record(record: &SubmissionAttempt, settle: &SettleHandler, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let id = record.id.clone();
    let line = |suffix: &str, text: String, strong: bool, warn: bool| {
        div()
            .id(ElementId::Name(
                format!("proofread-finish-history-{suffix}/{id}").into(),
            ))
            .role(Role::Label)
            .test_support()
            .aria_label(text.clone())
            .min_w_0()
            .whitespace_normal()
            .text_size(proofread_theme::BODY)
            .when(strong, |this| this.font_medium())
            .when(!strong, |this| this.text_size(proofread_theme::SMALL))
            .text_color(if warn {
                theme.warning
            } else if strong {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            .child(text)
    };
    let when = describe_time(record.at());
    let attempted = describe_time(record.attempted_at);
    let heading = format!("{} · {when}", state_words(record));
    let account = record
        .account
        .as_deref()
        .map_or_else(String::new, |login| format!(" · as {login}"));
    let mut card = div()
        .id(ElementId::Name(
            format!("proofread-finish-history-record/{id}").into(),
        ))
        .role(Role::ListItem)
        .test_support()
        .aria_label(heading.clone())
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .p_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.group_box)
        .child(
            gpui_kit::base::h_flex()
                .gap_1()
                .items_start()
                .child(
                    Icon::new(match state_symbol(record) {
                        StateSymbol::Sent => IconName::CircleCheck,
                        StateSymbol::NotSubmitted => IconName::CircleX,
                        StateSymbol::NotConfirmed => IconName::CircleAlert,
                    })
                    .size_4(),
                )
                .child(line("state", heading, true, record.is_uncertain())),
        );
    if record.is_uncertain() {
        card = card
            .child(line(
                "check",
                format!(
                    "Its findings are not treated as sent, and are not sent again by \
                     themselves. Check the pull request at {} first, then say what you \
                     found.",
                    record.address
                ),
                false,
                true,
            ))
            .child(
                gpui_kit::base::h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new(ElementId::Name(
                            format!("proofread-finish-history-on-github/{id}").into(),
                        ))
                        .xsmall()
                        .outline()
                        .label(format!("It is on {}", record.provider_title))
                        .accessibility_label(format!(
                            "It is on {}: record that you checked the pull request and \
                             this review is there",
                            record.provider_title
                        ))
                        .on_click({
                            let id = id.clone();
                            let settle = settle.clone();
                            move |_: &ClickEvent, window, cx| {
                                settle(
                                    Settle {
                                        id: id.clone(),
                                        on_forge: true,
                                    },
                                    window,
                                    cx,
                                )
                            }
                        }),
                    )
                    .child(
                        Button::new(ElementId::Name(
                            format!("proofread-finish-history-not-on-github/{id}").into(),
                        ))
                        .xsmall()
                        .outline()
                        .label(format!("It is not on {}", record.provider_title))
                        .accessibility_label(format!(
                            "It is not on {}: record that you checked the pull request \
                             and this review is not there",
                            record.provider_title
                        ))
                        .on_click({
                            let id = id.clone();
                            let settle = settle.clone();
                            move |_: &ClickEvent, window, cx| {
                                settle(
                                    Settle {
                                        id: id.clone(),
                                        on_forge: false,
                                    },
                                    window,
                                    cx,
                                )
                            }
                        }),
                    ),
            );
    }
    card = card
        .child(line(
            "where",
            format!(
                "{} · pull request {}{account}",
                record.destination, record.address
            ),
            false,
            false,
        ))
        .child(line(
            "revision",
            format!(
                "Verdict: {} · head {} · base {} · attempted {attempted}",
                record.verdict.words(),
                record.head,
                record.base
            ),
            false,
            false,
        ))
        .child(line(
            "link",
            match (record.state, record.by) {
                (State::Confirmed, By::Forge) => {
                    format!("The review on {}: {}", record.provider_title, record.link())
                }
                _ => format!("The pull request: {}", record.address),
            },
            false,
            false,
        ));
    if let Some(number) = &record.review_id {
        card = card.child(line(
            "review",
            format!("{} numbered the review {number}", record.provider_title),
            false,
            false,
        ));
    }
    if !record.note.is_empty() {
        card = card.child(line(
            "note",
            match (record.state, record.by) {
                (State::NotSubmitted, By::Forge) => {
                    format!("{} said: {}", record.provider_title, record.note)
                }
                _ => record.note.clone(),
            },
            false,
            false,
        ));
    }
    card = card.child(line(
        "summary",
        if record.body.is_empty() {
            "No summary: the review carried only its verdict and comments.".to_owned()
        } else {
            format!("Summary as sent: {}", record.body)
        },
        false,
        false,
    ));
    let comments = record
        .findings
        .iter()
        .filter(|copy| matches!(copy.place, Place::Line { .. }));
    for (index, copy) in comments.enumerate() {
        card = card.child(line(
            &format!("comment/{index}"),
            format!(
                "Comment as sent on {}: {}",
                crate::publications::place_words(&copy.place),
                copy.text
            ),
            false,
            false,
        ));
    }
    card.into_any_element()
}

fn history_note(provider_title: &str) -> String {
    format!(
        "What was sent, exactly as it was sent. Editing or removing a finding \
         never changes it, and nothing here changes {provider_title}."
    )
}
