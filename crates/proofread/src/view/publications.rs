//! The publication history: what this device sent to GitHub, and where.
//!
//! The history is read-only evidence kept apart from the private originals: a
//! record is the review as it was sent, so editing or removing a finding
//! changes none of it. Nothing here retracts, edits or deletes anything on
//! GitHub, and removing a record is not offered at all.
//!
//! An attempt that is not confirmed (no answer arrived, or the application
//! ended while GitHub held it) is shown as exactly that, with the pull request
//! to check and two ways to settle it once the reviewer has looked: "It is on
//! GitHub" and "It is not on GitHub". It is never settled by guessing.

use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::Button, dialog::Dialog};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _, rems,
};

use super::*;
use crate::coverage::describe_time;
use crate::publications::{By, Place, State, SubmissionAttempt, state_words};

impl Proofread {
    /// Show the publication history of the review on screen.
    pub(super) fn open_publications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if !self.is_forge_review() || self.review.findings.draft().is_none() {
            self.review.findings.say(
                "The publication history belongs to a pull request. Open one first; a local \
                 branch review sends nothing.",
            );
            cx.notify();
            return;
        }
        if self.review.submission.history_open {
            return;
        }
        // One dialog at a time: the form is closed first, with everything it
        // held kept.
        if self.review.submission.dialog.is_some() {
            self.close_submission(window, cx);
        }
        self.review.findings.ledger_mut().reload();
        self.review.submission.history_open = true;
        let this = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let view = this.clone();
            this.update(cx, |this, cx| this.render_publications(view, dialog, cx))
        });
        // The keyboard starts in the history, so reading and Tab begin there.
        self.review.submit_focus.focus(window, cx);
        cx.notify();
    }

    /// The reviewer checked the pull request and says what is there.
    fn settle_by_reviewer(
        &mut self,
        id: &str,
        on_forge: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                self.push_findings(cx);
            }
            Err(why) => self.review.findings.say(why),
        }
        // The button that was pressed is gone: the keyboard stays in the history.
        self.review.submit_focus.focus(window, cx);
        cx.notify();
    }

    fn render_publications(&self, this: Entity<Proofread>, dialog: Dialog, cx: &mut App) -> Dialog {
        let theme = cx.theme();
        let ledger = self.review.findings.ledger();
        let mut content = div()
            .id("proofread-history")
            .role(Role::Group)
            .test_support()
            .aria_label("Publication history")
            .track_focus(&self.review.submit_focus)
            .tab_stop(true)
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0();
        let note = history_note(&self.opened_provider_title(cx));
        content = content.child(
            div()
                .id("proofread-history-note")
                .role(Role::Label)
                .test_support()
                .aria_label(note.clone())
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(note),
        );
        if let Some(problem) = ledger.problem() {
            content = content.child(
                div()
                    .id("proofread-history-problem")
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(problem.to_owned())
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(problem.to_owned()),
            );
        } else if ledger.records().is_empty() {
            content = content.child(
                div()
                    .id("proofread-history-empty")
                    .role(Role::Status)
                    .test_support()
                    .aria_label("Nothing was sent from this review yet.")
                    .text_sm()
                    .child("Nothing was sent from this review yet."),
            );
        }
        for record in ledger.records().iter().rev() {
            content = content.child(self.render_record(&this, record, cx));
        }
        dialog
            .title("Publication history")
            // Enter presses the focused button (to settle an attempt); it
            // never dismisses the history.
            .on_ok(|_, _, _| false)
            .child(
                div()
                    .max_h(rems(30.))
                    .overflow_y_scrollbar()
                    .min_w_0()
                    .child(content),
            )
            .footer(
                gpui_kit::base::h_flex().justify_end().gap_2().child(
                    Button::new("proofread-history-close")
                        .small()
                        .outline()
                        .label("Close")
                        .accessibility_label("Close the publication history")
                        .on_click({
                            let this = this.clone();
                            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                window.close_dialog(cx);
                                this.update(cx, |view, cx| {
                                    view.review.submission.history_open = false;
                                    view.complete_deferred_close(cx);
                                });
                            }
                        }),
                ),
            )
            .on_close(move |_, _, cx| {
                this.update(cx, |view, cx| {
                    view.review.submission.history_open = false;
                    view.complete_deferred_close(cx);
                });
            })
    }

    fn render_record(
        &self,
        this: &Entity<Proofread>,
        record: &SubmissionAttempt,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = record.id.clone();
        let line = |suffix: &str, text: String, strong: bool, warn: bool| {
            div()
                .id(ElementId::Name(
                    format!("proofread-history-{suffix}/{id}").into(),
                ))
                .role(Role::Label)
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .whitespace_normal()
                .text_sm()
                .when(strong, |this| this.font_medium())
                .when(!strong, |this| this.text_xs())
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
                format!("proofread-history-record/{id}").into(),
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
            .child(line("state", heading, true, record.is_uncertain()));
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
                                format!("proofread-history-on-github/{id}").into(),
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
                                let (this, id) = (this.clone(), id.clone());
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    this.update(cx, |view, cx| {
                                        view.settle_by_reviewer(&id, true, window, cx)
                                    });
                                }
                            }),
                        )
                        .child(
                            Button::new(ElementId::Name(
                                format!("proofread-history-not-on-github/{id}").into(),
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
                                let (this, id) = (this.clone(), id.clone());
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    this.update(cx, |view, cx| {
                                        view.settle_by_reviewer(&id, false, window, cx)
                                    });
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
                format!("Comment as sent on {}: {}", copy.place.words(), copy.text),
                false,
                false,
            ));
        }
        card.into_any_element()
    }
}

/// The note above the publication history, naming the provider it concerns.
fn history_note(provider_title: &str) -> String {
    format!(
        "What was sent, exactly as it was sent. Editing or removing a finding \
         never changes it, and nothing here changes {provider_title}. Esc closes."
    )
}
