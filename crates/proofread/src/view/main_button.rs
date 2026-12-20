//! The one main button at the end of the row: what comes next, in one place.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui_kit::component::button::DropdownButton;
use gpui_kit::component::menu::PopupMenuItem;
use proofread_review::Verdict;

use super::finish_panel::FinishEvent;
use super::*;
use crate::words::plural;

/// A press this soon after the button became another one was meant for the
/// button that was there before.
pub(super) const SETTLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MainAction {
    ReviewCommit,
    ContinueReview,
    ReviewChanges,
    OpenFinish,
    Send,
    CopyHandoff,
    Done,
}

/// What the chevron beside the button holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MoreChoices {
    ReviewMenu,
    SaveHandoff,
}

/// What is on screen, as far as the button is concerned.
#[derive(Clone, Debug)]
pub(super) enum Subject {
    Commit {
        in_progress: bool,
        off: Option<String>,
    },
    Uncommitted {
        off: Option<String>,
    },
    Review {
        unsent: usize,
    },
    Sending {
        verdict: Option<Verdict>,
        findings: usize,
        off: Option<String>,
    },
    HandingOff {
        off: Option<String>,
    },
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MainButton {
    pub(super) id: &'static str,
    pub(super) action: MainAction,
    pub(super) label: String,
    /// Why it cannot be pressed.
    pub(super) off: Option<String>,
    pub(super) more: Option<MoreChoices>,
}

pub(super) fn main_button(subject: Subject) -> MainButton {
    let button = |id, action, label: &str| MainButton {
        id,
        action,
        label: label.to_owned(),
        off: None,
        more: None,
    };
    match subject {
        Subject::Commit {
            in_progress: false,
            off,
        } => MainButton {
            off,
            more: Some(MoreChoices::ReviewMenu),
            ..button(
                "proofread-review-commit",
                MainAction::ReviewCommit,
                "Review commit",
            )
        },
        Subject::Commit {
            in_progress: true, ..
        } => MainButton {
            more: Some(MoreChoices::ReviewMenu),
            ..button(
                "proofread-continue-review",
                MainAction::ContinueReview,
                "Continue review",
            )
        },
        Subject::Uncommitted { off } => MainButton {
            off,
            ..button(
                "proofread-uncommitted-review",
                MainAction::ReviewChanges,
                "Review changes",
            )
        },
        Subject::Review { unsent } => button(
            "proofread-finish-review",
            MainAction::OpenFinish,
            &match unsent {
                0 => "Finish review…".to_owned(),
                unsent => format!("Finish review ({unsent})…"),
            },
        ),
        Subject::Sending {
            verdict,
            findings,
            off,
        } => MainButton {
            off,
            ..button(
                "proofread-finish-send",
                MainAction::Send,
                &match verdict {
                    None => "Send review".to_owned(),
                    Some(chosen) if findings == 0 => chosen.words().to_owned(),
                    Some(chosen) => format!(
                        "{} · {}",
                        chosen.words(),
                        plural(findings, "finding", "findings")
                    ),
                },
            )
        },
        Subject::HandingOff { off } => MainButton {
            off,
            more: Some(MoreChoices::SaveHandoff),
            ..button(
                "proofread-finish-handoff-copy",
                MainAction::CopyHandoff,
                "Copy handoff",
            )
        },
        Subject::Finished => button("proofread-finish-done", MainAction::Done, "Done"),
    }
}

impl MainButton {
    /// About what it takes, in pixels at the base font.
    pub(super) fn width(&self) -> f32 {
        let words = self.label.chars().count() as f32 * 7.2 + 26.;
        if self.more.is_some() {
            words + 26.
        } else {
            words
        }
    }
}

/// Which button is drawn, and since when if another was there before it.
#[derive(Default)]
pub(super) struct Shown(Cell<(Option<MainAction>, Option<Instant>)>);

impl Shown {
    fn draw(&self, action: MainAction, now: Instant) {
        let (last, _) = self.0.get();
        if last != Some(action) {
            self.0.set((Some(action), last.map(|_| now)));
        }
    }

    fn takes_a_press(&self, now: Instant) -> bool {
        let (_, since) = self.0.get();
        since.is_none_or(|since| now.duration_since(since) >= SETTLE)
    }
}

impl Proofread {
    pub(super) fn main_button(&self, cx: &App) -> Option<MainButton> {
        if self.finish_is_open(cx) {
            return Some(main_button(self.review.finish.read(cx).subject(cx)));
        }
        let subject = match self.selected_entry(cx)? {
            _ if self.files_navigator(cx) => Subject::Review {
                unsent: self.review.findings.unsent_count(),
            },
            SelectedEntry::Local(_) => Subject::Commit {
                in_progress: self.continuing_review(cx).is_some(),
                off: self.review_preset_unavailable(review_menu::COMMIT_ALONE, cx),
            },
            SelectedEntry::Uncommitted => Subject::Uncommitted {
                off: self.uncommitted_review_off(cx)?,
            },
            _ => return None,
        };
        Some(main_button(subject))
    }

    pub(super) fn render_main_button(
        &self,
        button: MainButton,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let MainButton {
            id,
            action,
            label,
            off,
            more,
        } = button;
        self.main_shown.draw(action, cx.background_executor().now());
        let focus = window
            .use_keyed_state("proofread-main-button", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let provider = self.opened_provider_title(cx);
        let press = Button::new(id)
            .primary()
            .focus_ring(false)
            .track_focus(&focus)
            .label(label)
            .disabled(off.is_some());
        let press = match (&off, action) {
            (Some(why), _) => press.tooltip(why.clone()),
            (None, MainAction::ReviewCommit) => {
                press.tooltip("Review this commit alone. The arrow has the other ways to review it")
            }
            (None, MainAction::ContinueReview) => press.tooltip(
                "Return to the review in progress of the branch this commit is on, at the \
                 revisions it was pinned to",
            ),
            (None, MainAction::ReviewChanges) => {
                press.tooltip("Review every uncommitted file, staged or not, as it is now")
            }
            (None, MainAction::OpenFinish) => press.tooltip_with_action(
                "Choose the findings to send and send them",
                &crate::SubmitReview,
                Some(WORKSPACE_KEY_CONTEXT),
            ),
            (None, MainAction::Send) => press.tooltip_with_action(
                format!("Send the review to {provider}"),
                &crate::SendReview,
                Some(WORKSPACE_KEY_CONTEXT),
            ),
            (None, MainAction::CopyHandoff) => {
                press.tooltip("Put the previewed text on the clipboard")
            }
            (None, MainAction::Done) => press.tooltip_with_action(
                "Close Finish review",
                &crate::CloseFinishReview,
                Some(crate::FINISH_KEY_CONTEXT),
            ),
        };
        let press = match action {
            MainAction::CopyHandoff => {
                press.accessibility_label("Copy handoff: put the previewed text on the clipboard")
            }
            MainAction::Done => press.accessibility_label("Done: close Finish review"),
            _ => press,
        };
        let press = press.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.press_main_button(action, window, cx);
        }));
        let drawn = match more {
            None => press.into_any_element(),
            Some(MoreChoices::ReviewMenu) => match self.commit_to_review(cx) {
                Some(commit) => DropdownButton::new("proofread-review-menu")
                    .primary()
                    .button(press)
                    .menu_accessibility_label("Review this commit")
                    .dropdown_menu_with_anchor(
                        gpui_kit::Anchor::TopRight,
                        review_menu::commit_menu(commit, cx.entity()),
                    )
                    .into_any_element(),
                None => press.into_any_element(),
            },
            Some(MoreChoices::SaveHandoff) => {
                let view = cx.entity();
                let off = off.is_some();
                DropdownButton::new("proofread-finish-handoff-more")
                    .primary()
                    .button(press)
                    .menu_accessibility_label("More ways to hand off")
                    .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
                        let view = view.clone();
                        menu.item(PopupMenuItem::new("Save handoff…").disabled(off).on_click(
                            move |_, window, cx| {
                                view.update(cx, |this, cx| {
                                    this.apply_finish_event(FinishEvent::HandoffSave, window, cx)
                                });
                            },
                        ))
                    })
                    .into_any_element()
            }
        };
        let panel_open = self.finish_is_open(cx);
        let close = cx.listener(|this, _: &crate::CloseFinishReview, window, cx| {
            this.apply_finish_event(FinishEvent::Close, window, cx);
        });
        let theme = cx.theme();
        div()
            .flex_shrink_0()
            .rounded(theme.radius)
            .border_2()
            .border_color(proofread_theme::focus_outline(focused, theme))
            // The panel's button, though it is drawn outside the panel.
            .when(panel_open, |this| {
                this.key_context(crate::FINISH_KEY_CONTEXT).on_action(close)
            })
            .child(drawn)
            .into_any_element()
    }

    fn commit_to_review(&self, cx: &App) -> Option<String> {
        match self.selected_entry(cx)? {
            SelectedEntry::Local(description) => Some(description.metadata().id().to_owned()),
            _ => None,
        }
    }

    fn press_main_button(
        &mut self,
        action: MainAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .main_shown
            .takes_a_press(cx.background_executor().now())
        {
            return;
        }
        match action {
            MainAction::ReviewCommit => self.run_command("review-this-commit-only", window, cx),
            MainAction::ContinueReview => self.run_command("continue-review", window, cx),
            MainAction::ReviewChanges => self.review_uncommitted(window, cx),
            MainAction::OpenFinish => self.run_command("submit-review", window, cx),
            MainAction::Send => self.apply_finish_event(FinishEvent::Send, window, cx),
            MainAction::CopyHandoff => {
                self.apply_finish_event(FinishEvent::HandoffCopy, window, cx);
            }
            MainAction::Done => self.apply_finish_event(FinishEvent::Close, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(subject: Subject) -> (MainAction, String, Option<MoreChoices>) {
        let button = main_button(subject);
        (button.action, button.label, button.more)
    }

    #[test]
    fn a_commit_is_reviewed_or_its_review_is_continued_and_the_menu_stays_beside_both() {
        let menu = Some(MoreChoices::ReviewMenu);
        assert_eq!(
            said(Subject::Commit {
                in_progress: false,
                off: None
            }),
            (MainAction::ReviewCommit, "Review commit".to_owned(), menu)
        );
        assert_eq!(
            said(Subject::Commit {
                in_progress: true,
                off: None
            }),
            (
                MainAction::ContinueReview,
                "Continue review".to_owned(),
                menu
            )
        );
    }

    #[test]
    fn finishing_says_how_many_findings_are_unsent() {
        assert_eq!(
            said(Subject::Review { unsent: 0 }),
            (MainAction::OpenFinish, "Finish review…".to_owned(), None)
        );
        assert_eq!(said(Subject::Review { unsent: 2 }).1, "Finish review (2)…");
    }

    #[test]
    fn sending_names_the_verdict_and_keeps_the_reason_it_is_off() {
        let sending = |verdict, findings, off: Option<&str>| {
            main_button(Subject::Sending {
                verdict,
                findings,
                off: off.map(str::to_owned),
            })
        };
        let none = sending(None, 2, Some("Choose a verdict first."));
        assert_eq!(none.label, "Send review");
        assert_eq!(none.off.as_deref(), Some("Choose a verdict first."));
        assert_eq!(sending(Some(Verdict::Approve), 0, None).label, "Approve");
        let ready = sending(Some(Verdict::Approve), 2, None);
        assert_eq!(ready.label, "Approve · 2 findings");
        assert_eq!((ready.action, ready.off), (MainAction::Send, None));
    }

    #[test]
    fn a_handoff_is_copied_with_saving_beside_it_and_a_sent_review_is_done() {
        let off = Some("No findings are ticked.".to_owned());
        let copy = main_button(Subject::HandingOff { off: off.clone() });
        assert_eq!(copy.action, MainAction::CopyHandoff);
        assert_eq!((copy.off, copy.more), (off, Some(MoreChoices::SaveHandoff)));
        assert_eq!(
            said(Subject::Finished),
            (MainAction::Done, "Done".to_owned(), None)
        );
    }

    #[test]
    fn a_press_meant_for_the_button_before_this_one_is_not_taken() {
        let start = Instant::now();
        let shown = Shown::default();
        shown.draw(MainAction::OpenFinish, start);
        assert!(shown.takes_a_press(start), "nothing was there before it");
        shown.draw(MainAction::Send, start);
        shown.draw(MainAction::Send, start + SETTLE / 2);
        assert!(!shown.takes_a_press(start + SETTLE / 2));
        assert!(
            shown.takes_a_press(start + SETTLE),
            "drawing the same button again does not start the wait again"
        );
    }
}
