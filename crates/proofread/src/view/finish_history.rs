//! The publication history: what this device sent to GitHub, and where. It is
//! the last section of the Finish review panel, below what is about to be sent.
//!
//! The history is readonly evidence kept apart from the private originals: a
//! record is the review as it was sent, so editing or removing a finding
//! changes none of it. Nothing here retracts, edits or deletes anything on
//! GitHub, and removing a record is not offered at all.
//!
//! An attempt that is not confirmed (no answer arrived, or the application
//! ended while GitHub held it) is shown as exactly that, with the pull request
//! to check and two ways to settle it once the reviewer has looked: "It is on
//! GitHub" and "It is not on GitHub". It is never settled by guessing. Settling
//! changes the groups above, which are drawn from the same records.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, button::Button};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};

use std::rc::Rc;

use crate::publications::{StateSymbol, state_symbol, state_words};
use proofread_clock::describe_time;
use proofread_review_store::{By, Place, State, SubmissionAttempt};

/// What the history section draws, pushed in by the window.
pub(super) struct HistoryView<'a> {
    /// The ledger's records, oldest first; the section shows them newest first.
    pub(super) records: &'a [SubmissionAttempt],
    /// Why the ledger could not be read or kept, when it could not.
    pub(super) problem: Option<&'a str>,
    /// The title of the provider that opened the review.
    pub(super) provider_title: &'a str,
}

/// What the reviewer asks for in the section: a record that was not confirmed
/// is on the forge, or is not. The window applies it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settle {
    /// The record's id in the publication history.
    pub(super) id: String,
    /// Whether the reviewer found the review on the forge.
    pub(super) on_forge: bool,
}

/// How the section reports a [`Settle`]. The panel supplies it and passes the
/// settle on to the window, which applies it inside the click, as the click's
/// own handler used to.
pub(super) type SettleHandler = Rc<dyn Fn(Settle, &mut Window, &mut App)>;

/// The history section of the panel: every attempt, newest first.
pub(super) fn finish_history(
    view: &HistoryView<'_>,
    settle: &SettleHandler,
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
        .pt_2()
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .id("proofread-finish-history-heading")
                .role(Role::Heading)
                .test_support()
                .aria_label(heading.clone())
                .text_base()
                .font_medium()
                .child(heading),
        )
        .child(line(
            "proofread-finish-history-note",
            history_note(view.provider_title),
            false,
        ));
    if let Some(problem) = view.problem {
        section = section.child(line(
            "proofread-finish-history-problem",
            problem.to_owned(),
            true,
        ));
    } else if view.records.is_empty() {
        section = section.child(
            div()
                .id("proofread-finish-history-empty")
                .role(Role::Status)
                .test_support()
                .aria_label("Nothing was sent from this review yet.")
                .text_base()
                .child("Nothing was sent from this review yet."),
        );
    }
    for record in view.records.iter().rev() {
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
            .text_base()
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
        .bg(theme.muted)
        .child(
            // A symbol and words, so a state is never colour alone.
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
    // What the reviewer must do comes before the detail, so it is never
    // below the fold of a small window.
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
    // The words, exactly as sent.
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

/// The note above the publication history, naming the provider it concerns.
fn history_note(provider_title: &str) -> String {
    format!(
        "What was sent, exactly as it was sent. Editing or removing a finding \
         never changes it, and nothing here changes {provider_title}."
    )
}
