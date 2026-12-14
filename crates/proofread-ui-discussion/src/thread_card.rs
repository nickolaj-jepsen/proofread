//! A forge thread as a card: where it sits in the diff, in the Threads tab, and
//! the reply field that opens under it.
//!
//! A thread is other people's words on the forge. Its card says so in its label
//! ("Thread on GitHub · 2 comments") and in its form: a rule down its left edge
//! and a conversation of authors and times, where a finding's card is one block
//! of the reviewer's words with an Edit control. The one action on it is
//! "Reply on GitHub…", which opens a field under the thread; Ctrl+Enter replaces
//! the field, in the same place, with what will be posted and as which account,
//! and Ctrl+Shift+Enter posts it once. That confirmation leads with the facts
//! the reviewer checks — "Reply as grace on octo/proofread#12 · src/reader.rs:4"
//! — then says it is public and nothing has been sent, then shows the words
//! once; the account on this device, the destination and the request it will
//! make are behind a disclosure, as the review submission panel keeps its raw
//! request.
//!
//! The card is drawn from a snapshot and reports what the reviewer asked for
//! through [`Handlers`]; the workspace owns the reply and what it does.

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Escape, Textarea, TextareaState},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, FocusHandle, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, rems,
};
use proofread_keys::key_text;
use proofread_review_discussion::ThreadId;

use crate::discussion::{
    ReplyOutcome, ReplySettle, SettleHandler, ShownThread, ThreadHandler, ToggleHandler,
    comment_body, comment_line, epoch_seconds, heading, time_words,
};

/// A thread longer than this is folded to its first and last comments until the
/// reviewer opens it.
pub(crate) const FOLD_AFTER: usize = 3;

/// Where a card is drawn, which decides how it is framed. In the diff the Kit
/// frames every card itself; in the Threads tab the card draws its own frame and
/// says what the thread was written on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    InDiff,
    Column,
}

/// What the reply under a thread is showing.
#[derive(Clone)]
pub enum ReplyStage {
    /// The reviewer is writing, with the problem that stopped the last try.
    Writing { problem: Option<String> },
    /// The provider is describing the reply, or sending it.
    Working(String),
    /// The provider described it: what is shown is what will be posted.
    Confirm(Confirmation),
}

/// What will be posted, as the provider described it.
#[derive(Clone)]
pub struct Confirmation {
    pub account: String,
    pub request: String,
    pub text: String,
}

/// The reply that is open, as it is drawn under its thread.
#[derive(Clone)]
pub struct ReplyView {
    pub thread: ThreadId,
    pub input: Entity<TextareaState>,
    pub stage: ReplyStage,
    /// Where the keyboard is while the confirmation shows.
    pub focus: FocusHandle,
    /// The review and the pull request, in words: who it belongs to.
    pub subject: String,
    /// Where the thread is, compactly: `src/reader.rs:4`.
    pub place: String,
    /// The review and the thread, in words: where the reply goes. Said in full
    /// where the confirmation's details are.
    pub destination: String,
    /// Whether the confirmation shows the account, the destination and the
    /// request it will make.
    pub details_open: bool,
    /// Shows or hides what the confirmation keeps behind its disclosure.
    pub details: ToggleHandler,
    /// What an earlier send that was not confirmed means for sending again.
    pub warning: Option<String>,
    /// Whether no account is connected to post as.
    pub no_account: bool,
    pub provider: String,
}

/// Which stage the reply is at, without what that stage says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageKind {
    Writing,
    Working,
    Confirm,
}

impl ReplyView {
    /// What the reply shows apart from its text: the stage and what it says.
    pub fn look(&self) -> (StageKind, Option<&str>) {
        match &self.stage {
            ReplyStage::Writing { problem } => (StageKind::Writing, problem.as_deref()),
            ReplyStage::Working(words) => (StageKind::Working, Some(words)),
            ReplyStage::Confirm(_) => (StageKind::Confirm, None),
        }
    }
}

/// What the controls of a card ask for, by thread.
#[derive(Clone)]
pub struct Handlers {
    pub reply: ThreadHandler,
    pub select: ThreadHandler,
    pub settle: SettleHandler,
    pub fold: ThreadHandler,
    pub review: ThreadHandler,
    pub post: ThreadHandler,
    pub back: ThreadHandler,
    pub close: ThreadHandler,
    pub connect: ThreadHandler,
}

/// One card to draw.
pub struct Card<'a> {
    /// Keeps the element identities of one place's cards apart from another's.
    pub scope: &'static str,
    pub shown: &'a ShownThread,
    pub frame: Frame,
    /// Seconds since the epoch, for relative times.
    pub now: i64,
    /// Whether a long thread is open in full.
    pub unfolded: bool,
    /// The reply, when it is under this thread.
    pub reply: Option<&'a ReplyView>,
    /// Reports whether the reply is on screen.
    pub sentinel: Option<AnyElement>,
}

fn initials(author: &str) -> String {
    author
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// Draw the thread's card.
pub fn render(card: Card<'_>, handlers: &Handlers, cx: &App) -> AnyElement {
    let Card {
        scope,
        shown,
        frame,
        now,
        unfolded,
        reply,
        sentinel,
    } = card;
    let theme = cx.theme();
    let id = shown.thread.id().clone();
    let key = |kind: &str| -> ElementId {
        ElementId::Name(format!("proofread-{scope}-{kind}/{}", id.as_str()).into())
    };
    let comments = shown.thread.comments();
    let folded = comments.len() > FOLD_AFTER && !unfolded;
    let hidden = comments.len().saturating_sub(2);
    let comment = |index: usize| {
        let comment = &comments[index];
        let age = epoch_seconds(comment.created_at()).map_or_else(
            || time_words(comment.created_at()),
            |then| proofread_clock::relative(now, then),
        );
        let exact = time_words(comment.created_at());
        div()
            .id(ElementId::Name(
                format!(
                    "proofread-{scope}-comment/{}/{}",
                    shown.thread.id().as_str(),
                    comment.id()
                )
                .into(),
            ))
            .role(Role::ListItem)
            .test_support()
            .aria_label(comment_line(comment))
            .flex()
            .flex_col()
            .gap_px()
            .min_w_0()
            .child(
                div()
                    .id(ElementId::Name(
                        format!(
                            "proofread-{scope}-comment-head/{}/{}",
                            shown.thread.id().as_str(),
                            comment.id()
                        )
                        .into(),
                    ))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(proofread_theme::SMALL)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(exact.clone()).build(window, cx)
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size_5()
                            .rounded_full()
                            .bg(theme.muted)
                            .text_color(theme.muted_foreground)
                            .child(initials(comment.author())),
                    )
                    .child(
                        div()
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(comment.author().to_owned()),
                    )
                    .child(div().text_color(theme.muted_foreground).child(age)),
            )
            .child(
                div().min_w_0().child(comment_body(
                    ElementId::Name(
                        format!(
                            "proofread-{scope}-comment-body/{}/{}",
                            shown.thread.id().as_str(),
                            comment.id()
                        )
                        .into(),
                    ),
                    comment.body(),
                )),
            )
    };
    let mut body = div().flex().flex_col().gap_2().min_w_0();
    if folded {
        let fold = handlers.fold.clone();
        let thread = id.clone();
        body = body
            .child(comment(0))
            .child(
                Button::new(key("fold"))
                    .xsmall()
                    .ghost()
                    .label(format!(
                        "Show {hidden} more comment{}",
                        if hidden == 1 { "" } else { "s" }
                    ))
                    .accessibility_label(format!(
                        "Show the {hidden} comments between the first and the last"
                    ))
                    .on_click(move |_: &ClickEvent, window, cx| fold(&thread, window, cx)),
            )
            .child(comment(comments.len() - 1));
    } else {
        for index in 0..comments.len() {
            body = body.child(comment(index));
        }
        if comments.len() > FOLD_AFTER {
            let fold = handlers.fold.clone();
            let thread = id.clone();
            body = body.child(
                Button::new(key("fold"))
                    .xsmall()
                    .ghost()
                    .label("Fold the thread")
                    .accessibility_label("Fold this thread to its first and last comments")
                    .on_click(move |_: &ClickEvent, window, cx| fold(&thread, window, cx)),
            );
        }
    }

    let outcome = shown.outcome.as_ref().map(|outcome| {
        let words = outcome.words(&shown.provider);
        let alert = !matches!(outcome, ReplyOutcome::Sent);
        div()
            .id(key("outcome"))
            .role(if alert { Role::Alert } else { Role::Status })
            .test_support()
            .aria_label(words.clone())
            .text_size(proofread_theme::SMALL)
            .text_color(if alert {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .child(words)
    });
    let unsent = shown
        .unsent
        .as_ref()
        // While the reply is open, its own field or confirmation holds the text:
        // the card does not say it again above it.
        .filter(|_| shown.unconfirmed.is_none() && reply.is_none())
        .map(|unsent| {
            let said = format!(
                "Unsent reply · not on {}: {}",
                shown.provider,
                crate::discussion::first_words(unsent, 80)
            );
            div()
                .id(key("unsent"))
                .role(Role::Label)
                .test_support()
                .aria_label(said.clone())
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(said)
        });
    let unconfirmed = shown.unconfirmed.as_ref().map(|unconfirmed| {
        let settle = |name: &'static str, label: String, how: ReplySettle| {
            let (handler, thread) = (handlers.settle.clone(), id.clone());
            Button::new(key(name))
                .xsmall()
                .outline()
                .accessibility_label(label.clone())
                .label(label)
                .on_click(move |_: &ClickEvent, window, cx| handler(&thread, how, window, cx))
        };
        let said = unconfirmed.words(&shown.provider);
        // One short notice, not two: what is not known, then the hint when the
        // thread already holds the text. The whole of it is the notice's name.
        let notice = match unconfirmed.hint() {
            Some(hint) => format!("{said} {hint}"),
            None => said,
        };
        let tooltip = notice.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(key("unconfirmed"))
                    .role(Role::Alert)
                    .test_support()
                    .aria_label(notice.clone())
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                            .build(window, cx)
                    })
                    .min_w_0()
                    .line_clamp(2)
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.warning)
                    .child(notice),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(settle(
                        "settle-on",
                        format!("It is on {}", shown.provider),
                        ReplySettle::OnForge,
                    ))
                    .child(settle(
                        "settle-off",
                        format!("It is not on {}", shown.provider),
                        ReplySettle::NotOnForge,
                    ))
                    .child(settle(
                        "discard",
                        "Discard".to_owned(),
                        ReplySettle::Discard,
                    )),
            )
    });
    let replying = reply.is_some();
    let reply_button = (shown.replyable && !replying).then(|| {
        let (handler, thread) = (handlers.reply.clone(), id.clone());
        Button::new(key("reply"))
            .xsmall()
            .outline()
            .label(if shown.unsent.is_some() {
                format!("Continue reply on {}…", shown.provider)
            } else {
                format!("Reply on {}…", shown.provider)
            })
            .accessibility_label(format!("Reply in this thread on {}", shown.provider))
            .on_click(move |_: &ClickEvent, window, cx| handler(&thread, window, cx))
    });
    let no_reply = shown
        .reply_unsupported
        .as_ref()
        .filter(|_| !shown.replyable)
        .map(|title| {
            let said = format!(
                "{title} does not support replies from Proofread: there is no way to reply in \
                 this thread from here."
            );
            div()
                .id(key("no-reply"))
                .role(Role::Status)
                .test_support()
                .aria_label(said.clone())
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(said)
        });
    let heading_words = heading(shown);
    let place = (frame == Frame::Column).then(|| {
        let words = shown.place();
        div()
            .id(key("place"))
            .role(Role::Label)
            .test_support()
            .aria_label(words.clone())
            .min_w_0()
            .whitespace_normal()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(words)
    });
    let (select, thread) = (handlers.select.clone(), id.clone());
    div()
        .id(ElementId::Name(
            format!("proofread-{scope}/{}", id.as_str()).into(),
        ))
        .role(Role::Group)
        .test_support()
        .aria_label(crate::discussion::thread_label(shown))
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w_0()
        .text_base()
        .text_color(theme.foreground)
        // In the diff a thread sits on the background, between the diff's
        // own rules, where a finding is tinted: the boards tell the two apart by
        // that and by their words. It fills the diff's frame around it (the
        // Kit pads an annotation by three quarters of a rem). The selected
        // thread has the list's selected fill.
        .when(frame == Frame::InDiff, |this| {
            this.mx(gpui_kit::rems(-0.75))
                .my(gpui_kit::rems(-0.75))
                .px_3()
                .py_2()
                .bg(theme.background)
        })
        .when(frame == Frame::Column, |this| {
            this.mx_2()
                .my_1()
                .py_2()
                .px_2()
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
        })
        .when(shown.selected, |this| this.bg(theme.list_active))
        .on_click(move |_: &ClickEvent, window, cx| select(&thread, window, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id(key("heading"))
                        .role(Role::Label)
                        .test_support()
                        .aria_label(heading_words.clone())
                        .flex_1()
                        .min_w_0()
                        .text_size(proofread_theme::SMALL)
                        .font_medium()
                        .text_color(theme.muted_foreground)
                        .child(heading_words),
                )
                .children(reply_button),
        )
        .children(place)
        // A reply that may or may not be on the forge asks for a decision, so
        // its notice and its three ways out come first, where the card's top is,
        // not below however many comments the thread holds.
        .children(unconfirmed)
        .child(body)
        .children(outcome)
        .children(unsent)
        .children(no_reply)
        .children(reply.map(|reply| reply_area(scope, reply, handlers, sentinel, cx)))
        .into_any_element()
}

/// The reply under a thread: the field, or what it will post, or the wait.
fn reply_area(
    scope: &'static str,
    reply: &ReplyView,
    handlers: &Handlers,
    sentinel: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let provider = reply.provider.clone();
    let thread = reply.thread.clone();
    let _ = scope;
    // A secondary line: the details a reviewer checks when they want them, not
    // the facts they read first.
    let quiet = |id: &'static str, text: String| {
        div()
            .id(id)
            .role(Role::Label)
            .test_support()
            .aria_label(text.clone())
            .min_w_0()
            .whitespace_normal()
            .text_size(proofread_theme::SMALL)
            .text_color(theme.muted_foreground)
            .child(text)
    };
    let content = match &reply.stage {
        ReplyStage::Working(words) => div()
            .id("proofread-reply-working")
            .role(Role::Status)
            .test_support()
            .aria_label(words.clone())
            .text_base()
            .text_color(theme.muted_foreground)
            .child(words.clone())
            .into_any_element(),
        ReplyStage::Confirm(confirmation) => {
            let (back, post) = (handlers.back.clone(), handlers.post.clone());
            let (back_thread, post_thread) = (thread.clone(), thread.clone());
            let (key_back_thread, key_post_thread) = (thread.clone(), thread.clone());
            let (key_back, key_post) = (handlers.back.clone(), handlers.post.clone());
            let account = confirmation.account.trim();
            // Who posts it, on which pull request, and where in it: the facts a
            // reviewer checks before a public reply, in one line.
            let subject = if reply.subject.is_empty() {
                "this pull request".to_owned()
            } else {
                reply.subject.clone()
            };
            let lead = if account.is_empty() {
                format!("Reply on {subject} · {}", reply.place)
            } else {
                format!("Reply as {account} on {subject} · {}", reply.place)
            };
            // Nothing is sent yet, and posting is public: said once, where the
            // reviewer cannot miss it.
            let consequence = format!(
                "Nothing has been sent yet. Posting is public to the pull request's \
                 participants. {} posts · {} goes back and keeps your text.",
                key_text(&crate::PostReply, cx).unwrap_or_default(),
                key_text(&crate::BackToReply, cx).unwrap_or_default(),
            );
            // The transport — the account on this device, where the thread is
            // and the request itself — is behind the disclosure, as the review
            // submission panel keeps its raw request, so it is there to check
            // and never the first thing to read.
            let mut spoken = format!(
                "Confirm the reply before it is posted. {lead}. {consequence} Posting to \
                 {provider}: {} Request: {}",
                reply.destination, confirmation.request
            );
            if !account.is_empty() {
                spoken.push_str(&format!(
                    " Posted as {account}, the account connected on this device."
                ));
            }
            let details_open = reply.details_open;
            let toggle = reply.details.clone();
            let details = details_open.then(|| {
                div()
                    .id("proofread-reply-confirm-details-body")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(quiet(
                        "proofread-reply-confirm-account",
                        if account.is_empty() {
                            "Posted as: the account connected on this device".to_owned()
                        } else {
                            format!("Posted as: {account} (the account connected on this device)")
                        },
                    ))
                    .child(quiet(
                        "proofread-reply-confirm-destination",
                        format!("Posting to {provider}: {}", reply.destination),
                    ))
                    .child(quiet(
                        "proofread-reply-confirm-request",
                        confirmation.request.clone(),
                    ))
            });
            div()
                .id("proofread-reply-confirmation")
                .role(Role::Group)
                .test_support()
                .aria_label(spoken)
                .track_focus(&reply.focus)
                .tab_stop(true)
                // A click in what will be posted keeps the keyboard here: the
                // diff around it would take it, and Ctrl+Shift+Enter and Esc
                // belong to this confirmation.
                .on_mouse_down(gpui_kit::MouseButton::Left, {
                    let focus = reply.focus.clone();
                    move |_, window, cx| {
                        focus.focus(window, cx);
                        cx.stop_propagation();
                    }
                })
                .key_context(crate::REPLY_CONFIRM_KEY_CONTEXT)
                .on_action(move |_: &crate::PostReply, window, cx| {
                    key_post(&key_post_thread, window, cx)
                })
                .on_action(move |_: &crate::BackToReply, window, cx| {
                    key_back(&key_back_thread, window, cx)
                })
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-reply-confirm-lead")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(lead.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_base()
                        .font_medium()
                        .child(lead),
                )
                .child(quiet("proofread-reply-confirm-note", consequence))
                .children(reply.warning.clone().map(|warning| {
                    div()
                        .id("proofread-reply-confirm-unconfirmed")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(warning.clone())
                        .min_w_0()
                        .whitespace_normal()
                        .text_base()
                        .font_medium()
                        .text_color(theme.warning)
                        .child(warning)
                }))
                .child(
                    div()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child("Exact text of your reply:"),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_h(rems(10.))
                        .overflow_y_scrollbar()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted)
                        .child(
                            div()
                                .id("proofread-reply-confirm-text")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(confirmation.text.clone())
                                .min_w_0()
                                .whitespace_normal()
                                .px_2()
                                .py_1()
                                .child(confirmation.text.clone()),
                        ),
                )
                // The trigger sits above what it opens, so opening it never
                // moves the control that closed it again.
                .child(
                    Button::new("proofread-reply-confirm-details")
                        .small()
                        .ghost()
                        .label(if details_open {
                            "Hide request details"
                        } else {
                            "Request details…"
                        })
                        .accessibility_label(if details_open {
                            "Hide the account, the destination and the request this reply will \
                             make"
                        } else {
                            "Show the account, the destination and the request this reply will \
                             make"
                        })
                        .on_click(move |_: &ClickEvent, window, cx| toggle(window, cx)),
                )
                .children(details)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1())
                        .child(
                            Button::new("proofread-reply-back")
                                .small()
                                .ghost()
                                .label("Back to editing")
                                .accessibility_label(
                                    "Go back to editing the reply; nothing is sent",
                                )
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    back(&back_thread, window, cx)
                                }),
                        )
                        .child(
                            Button::new("proofread-reply-post")
                                .small()
                                .primary()
                                .label("Post reply")
                                .accessibility_label(format!(
                                    "Post this reply on {provider}. {}",
                                    key_text(&crate::PostReply, cx).unwrap_or_default()
                                ))
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    post(&post_thread, window, cx)
                                }),
                        ),
                )
                .into_any_element()
        }
        ReplyStage::Writing { problem } => {
            let (review, close, connect) = (
                handlers.review.clone(),
                handlers.close.clone(),
                handlers.connect.clone(),
            );
            let (review_thread, close_thread, connect_thread) =
                (thread.clone(), thread.clone(), thread.clone());
            let ctrl_enter = proofread_keys::save_cap(cx);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-reply-destination")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(format!(
                            "Reply in this thread on {provider}: {}",
                            reply.destination
                        ))
                        .text_size(proofread_theme::SMALL)
                        .font_medium()
                        .child(format!("Replying on {provider}: {}", reply.destination)),
                )
                .child(
                    div()
                        .id("proofread-reply-note")
                        .role(Role::Label)
                        .test_support()
                        .aria_label(format!(
                            "This reply is posted to {provider} in this thread, where the pull \
                             request's participants can read it, once you confirm. It is not a \
                             finding. Until then it is not sent."
                        ))
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "Public on {provider} once you confirm, and not a finding. Until \
                             then it stays on this device."
                        )),
                )
                .children(reply.no_account.then(|| {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("proofread-reply-no-account")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(format!(
                                    "No {provider} account is connected, so this reply cannot be \
                                     posted yet. Your words are kept."
                                ))
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.warning)
                                .child(format!(
                                    "No {provider} account is connected, so this reply cannot \
                                     be posted yet. Your words are kept."
                                )),
                        )
                        .child(
                            Button::new("proofread-reply-connect")
                                .xsmall()
                                .outline()
                                .label("Connect account…")
                                .accessibility_label(format!("Connect a {provider} account"))
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    connect(&connect_thread, window, cx)
                                }),
                        )
                }))
                .child(
                    Textarea::new(&reply.input)
                        .accessibility_id("proofread-reply-text")
                        .aria_label("Reply text")
                        .h(rems(4.5)),
                )
                .children(problem.clone().map(|problem| {
                    div()
                        .id("proofread-reply-problem")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(problem.clone())
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.danger)
                        .child(problem)
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("proofread-reply-keep")
                                .role(Role::Label)
                                .test_support()
                                .aria_label(format!(
                                    "{} shows what will be posted. {} closes and keeps this text",
                                    proofread_keys::save_text(cx),
                                    proofread_keys::escape_text(cx)
                                ))
                                .flex_1()
                                .min_w_0()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "{} shows what will be posted · {} closes and keeps your text",
                                    proofread_keys::save_text(cx),
                                    proofread_keys::escape_text(cx)
                                )),
                        )
                        .child(
                            Button::new("proofread-reply-cancel")
                                .small()
                                .outline()
                                .label("Close")
                                .accessibility_label("Close the field and keep the unsent text")
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    close(&close_thread, window, cx)
                                }),
                        )
                        .child(
                            Button::new("proofread-reply-review")
                                .small()
                                .primary()
                                .label("Review reply…")
                                .accessibility_label(format!(
                                    "Review this reply before posting it on {provider}"
                                ))
                                .when_some(ctrl_enter, |button, key| {
                                    button.child(div().ml_1().child(key))
                                })
                                .on_click(move |_: &ClickEvent, window, cx| {
                                    review(&review_thread, window, cx)
                                }),
                        ),
                )
                .into_any_element()
        }
    };
    let close = handlers.close.clone();
    let closing = reply.thread.clone();
    div()
        .id("proofread-reply-editor")
        .role(Role::Group)
        .test_support()
        .aria_label(format!("Reply in this thread on {provider}"))
        .relative()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .max_w(rems(48.))
        // The text field's Escape reaches here when it has nothing of its own to
        // dismiss: the field closes, and what was typed is kept.
        .on_action(move |_: &Escape, window: &mut Window, cx: &mut App| close(&closing, window, cx))
        .children(sentinel)
        .child(content)
        .into_any_element()
}
