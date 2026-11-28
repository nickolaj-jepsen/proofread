//! A pull request's existing discussion in the workspace: the threads other
//! people started, where they are shown, and how a reply to one is kept apart
//! from a private finding.
//!
//! A thread is shared feedback fetched from the forge. A finding is the
//! reviewer's own, private note. The two never share a card, a count, a list or
//! a command: a thread says it is a GitHub thread and names who wrote it, a
//! finding says it is private and not sent, and answering a thread is its own
//! action with its own words, "Reply in this thread on GitHub". Reading a
//! thread or writing a reply marks nothing read: neither is coverage.
//!
//! Text is shown exactly as it was written. Nothing here interprets markup.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::Button};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use proofread_review::{
    ConversationItem, ConversationKind, Placement, SharedThread, Side, ThreadComment, ThreadId,
    ThreadLocation,
};

use crate::drafts::DraftStore;
use crate::findings::ReviewScope;

/// The words that say, wherever a thread is read, that it is shared and where
/// it comes from.
pub(crate) fn thread_note(provider: &str) -> String {
    format!("{provider} thread")
}

/// The keys of the discussion, said where the keys of the diff are.
pub(crate) fn thread_keys(provider: &str) -> String {
    format!(
        " · {provider} threads: Ctrl+Alt+N next · Ctrl+Alt+P previous · \
         Ctrl+Alt+R reply · Ctrl+Alt+T discussion · Ctrl+Alt+Shift+T refresh"
    )
}

/// What became of the last attempt to post a reply to one thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReplyOutcome {
    /// GitHub accepted it, and the thread shows it.
    Sent,
    /// GitHub answered and did not take it.
    NotPosted(String),
    /// There was no answer, so it is not known whether GitHub took it.
    Unknown(String),
    /// It could not even be prepared, so nothing was sent.
    NotPrepared(String),
}

impl ReplyOutcome {
    /// The words the thread says about it.
    pub(crate) fn words(&self, provider: &str) -> String {
        match self {
            Self::Sent => format!("Reply sent to {provider}. It is now part of this thread."),
            Self::NotPosted(why) => format!("Reply NOT posted. {why} Your text is kept."),
            Self::Unknown(why) => format!(
                "Reply NOT confirmed. {why} Refresh the discussion to check whether it arrived. \
                 Your text is kept."
            ),
            Self::NotPrepared(why) => {
                format!("Reply NOT posted: nothing was sent. {why} Your text is kept.")
            }
        }
    }

    fn is_alert(&self) -> bool {
        !matches!(self, Self::Sent)
    }
}

/// One thread as the detail region draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShownThread {
    pub(crate) thread: SharedThread,
    pub(crate) placement: Placement,
    /// The reviewer's unsent reply, kept privately.
    pub(crate) unsent: Option<String>,
    pub(crate) outcome: Option<ReplyOutcome>,
    /// Whether it is the thread the thread commands act on.
    pub(crate) selected: bool,
    /// Whether a reply can be started from here.
    pub(crate) replyable: bool,
    /// The provider's title when it supplies threads but does not take
    /// replies from Proofread, so the card can say so instead of showing no
    /// reply control without a word.
    pub(crate) reply_unsupported: Option<String>,
    /// The title of the provider the thread comes from.
    pub(crate) provider: String,
}

impl ShownThread {
    /// Where the thread is, in words.
    pub(crate) fn place(&self) -> String {
        place_words(&self.thread, &self.placement)
    }

    /// The file the thread is on, when the comparison shows it there.
    pub(crate) fn shown_path(&self) -> Option<&str> {
        match &self.placement {
            Placement::Line { path, .. } | Placement::File { path } => Some(path),
            Placement::Outdated => None,
        }
    }
}

/// Where a thread is, in words: the same phrase the card, the list and the
/// confirmation use. An outdated thread keeps its original place and revision.
pub(crate) fn place_words(thread: &SharedThread, placement: &Placement) -> String {
    match (placement, thread.location()) {
        (Placement::Line { path, side, line }, _) => {
            format!("line {line} of {path} ({} side)", side_word(*side))
        }
        (Placement::File { path }, _) => format!("file {path} (file-level)"),
        (Placement::Outdated, ThreadLocation::Line { path, original, .. }) => format!(
            "outdated: line {} of {path} ({} side), made on revision {}",
            original.line(),
            side_word(original.side()),
            short_revision(original.revision())
        ),
        (Placement::Outdated, ThreadLocation::File { path }) => {
            format!("outdated: file {path} (file-level), not in this comparison")
        }
    }
}

fn side_word(side: Side) -> &'static str {
    match side {
        Side::Original => "original",
        Side::Modified => "modified",
    }
}

fn short_revision(revision: &str) -> String {
    revision.chars().take(7).collect()
}

/// A forge time as a reader's line: `2026-01-02T03:04:05Z` is
/// `2026-01-02 03:04 UTC`. A time in another shape is shown as it came.
pub(crate) fn time_words(time: &str) -> String {
    match time
        .strip_suffix('Z')
        .and_then(|time| time.split_once('T'))
        .filter(|(date, clock)| date.len() == 10 && clock.len() >= 5)
    {
        Some((date, clock)) => format!("{date} {} UTC", &clock[..5]),
        None => time.to_owned(),
    }
}

/// The count of threads, said as a phrase for a row's name.
pub(crate) fn count_phrase(count: usize, provider: &str) -> String {
    match count {
        1 => format!("1 {provider} thread"),
        count => format!("{count} {provider} threads"),
    }
}

/// The first words of a comment, for a line that points at it.
pub(crate) fn first_words(text: &str, limit: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let head: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// One comment as a line of the thread's accessible name.
pub(crate) fn comment_line(comment: &ThreadComment) -> String {
    format!(
        "{} ({}): {}",
        comment.author(),
        time_words(comment.created_at()),
        comment.body()
    )
}

/// The whole of a thread as one accessible name.
pub(crate) fn thread_label(shown: &ShownThread) -> String {
    let mut label = format!("{} on {}", thread_note(&shown.provider), shown.place());
    for comment in shown.thread.comments() {
        label.push_str(" | ");
        label.push_str(&comment_line(comment));
    }
    if let Some(outcome) = &shown.outcome {
        label.push_str(" | ");
        label.push_str(&outcome.words(&shown.provider));
    }
    if shown.selected {
        label.push_str(" | Selected thread: Ctrl+Alt+R replies in it");
    }
    if let Some(unsent) = &shown.unsent {
        label.push_str(&format!(
            " | Unsent reply, private to this device: {}",
            first_words(unsent, 80)
        ));
    }
    label
}

/// What a card's buttons ask for, by thread.
pub(crate) type ThreadHandler = Rc<dyn Fn(&ThreadId, &mut Window, &mut App)>;

/// One thread as a card: that it is a GitHub thread and where, every comment
/// with its author and time, what became of the last reply, and the one action
/// that answers it.
///
/// `scope` keeps the element identities of one place's cards distinct from
/// another's: the same thread may be shown in the diff and in the discussion
/// list.
pub(crate) fn card(
    scope: &'static str,
    shown: &ShownThread,
    on_reply: ThreadHandler,
    on_select: ThreadHandler,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let id = shown.thread.id().clone();
    let reply_id = id.clone();
    let select_id = id.clone();
    let selected = shown.selected;
    let mut body = div().flex().flex_col().gap_1().min_w_0();
    for comment in shown.thread.comments() {
        body = body.child(
            div()
                .id(ElementId::Name(
                    format!("proofread-{scope}-comment/{}/{}", id.as_str(), comment.id()).into(),
                ))
                .role(Role::ListItem)
                .test_support()
                .aria_label(comment_line(comment))
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(comment.author().to_owned()),
                        )
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(time_words(comment.created_at())),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .child(comment.body().to_owned()),
                ),
        );
    }
    let outcome = shown.outcome.as_ref().map(|outcome| {
        let words = outcome.words(&shown.provider);
        div()
            .id(ElementId::Name(
                format!("proofread-{scope}-outcome/{}", id.as_str()).into(),
            ))
            .role(if outcome.is_alert() {
                Role::Alert
            } else {
                Role::Status
            })
            .test_support()
            .aria_label(words.clone())
            .text_xs()
            .text_color(if outcome.is_alert() {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .child(words)
    });
    let unsent = shown.unsent.as_ref().map(|unsent| {
        let said = format!(
            "Unsent reply · private to this device, not on {}: {}",
            shown.provider,
            first_words(unsent, 80)
        );
        div()
            .id(ElementId::Name(
                format!("proofread-{scope}-unsent/{}", id.as_str()).into(),
            ))
            .role(Role::Label)
            .test_support()
            .aria_label(said.clone())
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(said)
    });
    let heading = format!(
        "{} · {} · {}{}",
        thread_note(&shown.provider),
        shown.place(),
        match shown.thread.comments().len() {
            1 => "1 comment".to_owned(),
            count => format!("{count} comments"),
        },
        if selected { " · selected" } else { "" }
    );
    div()
        .id(ElementId::Name(
            format!("proofread-{scope}/{}", id.as_str()).into(),
        ))
        .role(Role::Group)
        .test_support()
        .aria_label(thread_label(shown))
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .mx_2()
        .my_1()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .border_2()
        .border_color(if selected {
            theme.primary
        } else {
            theme.border
        })
        .bg(theme.background)
        .text_color(theme.foreground)
        .text_sm()
        .on_click(move |_: &ClickEvent, window, cx| on_select(&select_id, window, cx))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(heading),
        )
        .child(body)
        .children(outcome)
        .children(unsent)
        .children(
            shown
                .reply_unsupported
                .as_ref()
                .filter(|_| !shown.replyable)
                .map(|title| {
                    let said = format!(
                        "{title} does not support replies from Proofread: there is no way to \
                         reply in this thread from here."
                    );
                    div()
                        .id(ElementId::Name(
                            format!("proofread-{scope}-no-reply/{}", id.as_str()).into(),
                        ))
                        .role(Role::Status)
                        .test_support()
                        .aria_label(said.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(said)
                }),
        )
        .when(shown.replyable, |this| {
            this.child(
                div().flex().items_center().gap_2().child(
                    Button::new(ElementId::Name(
                        format!("proofread-{scope}-reply/{}", id.as_str()).into(),
                    ))
                    .xsmall()
                    .outline()
                    .label(if shown.unsent.is_some() {
                        format!("Continue reply on {}…", shown.provider)
                    } else {
                        format!("Reply on {}…", shown.provider)
                    })
                    .accessibility_label(format!("Reply in this thread on {}", shown.provider))
                    .tooltip(format!(
                        "Reply in this thread on {}. Ctrl+Alt+R",
                        shown.provider
                    ))
                    .on_click(move |_: &ClickEvent, window, cx| on_reply(&reply_id, window, cx)),
                ),
            )
        })
        .into_any_element()
}

/// One item of the pull request's conversation, read-only.
pub(crate) fn conversation_row(item: &ConversationItem, index: usize, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let comment = item.comment();
    let what = match item.kind() {
        ConversationKind::Comment => "Conversation comment".to_owned(),
        ConversationKind::Summary { state } => {
            format!(
                "Review summary ({})",
                state.to_ascii_lowercase().replace('_', " ")
            )
        }
    };
    let label = format!("{what} by {}", comment_line(comment));
    div()
        .id(ElementId::Name(
            format!("proofread-conversation/{index}").into(),
        ))
        .role(Role::ListItem)
        .test_support()
        .aria_label(label)
        .flex()
        .flex_col()
        .min_w_0()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .child(
            div()
                .flex()
                .gap_2()
                .text_color(theme.muted_foreground)
                .child(what)
                .child(div().font_medium().child(comment.author().to_owned()))
                .child(time_words(comment.created_at())),
        )
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .child(comment.body().to_owned()),
        )
        .into_any_element()
}

/// The reviewer's unsent replies of the review on screen.
///
/// They are private text: kept on this device beside the review's draft,
/// published by nothing but the confirmed reply, and never part of the findings.
#[derive(Default)]
pub(crate) struct Replies {
    store: Option<DraftStore>,
    scope: Option<ReviewScope>,
    texts: BTreeMap<String, String>,
}

impl Replies {
    pub(crate) fn with_store(store: Option<DraftStore>) -> Self {
        Self {
            store,
            ..Self::default()
        }
    }

    /// Open the replies of the review `scope` names, or none when no review is
    /// shown. Returns whether the open replies changed.
    pub(crate) fn follow(&mut self, scope: Option<ReviewScope>) -> bool {
        let same = match (&self.scope, &scope) {
            (Some(open), Some(wanted)) => {
                open.source == wanted.source && open.review == wanted.review
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            self.scope = scope;
            return false;
        }
        self.texts = match (&self.store, &scope) {
            (Some(store), Some(scope)) => store.load_replies(&scope.source, &scope.review),
            _ => BTreeMap::new(),
        };
        self.scope = scope;
        true
    }

    /// The review the open replies belong to.
    pub(crate) fn scope(&self) -> Option<&ReviewScope> {
        self.scope.as_ref()
    }

    /// The unsent reply to a thread, when there is one.
    pub(crate) fn get(&self, thread: &ThreadId) -> Option<&str> {
        self.texts.get(thread.as_str()).map(String::as_str)
    }

    /// Keep `text` as the unsent reply to a thread, or forget it when blank.
    /// Returns whether it reached this device.
    pub(crate) fn set(&mut self, thread: &ThreadId, text: &str) -> bool {
        if text.trim().is_empty() {
            self.texts.remove(thread.as_str());
        } else {
            self.texts
                .insert(thread.as_str().to_owned(), text.to_owned());
        }
        self.keep()
    }

    /// Forget the unsent reply to a thread, as the reply it held was posted.
    pub(crate) fn clear(&mut self, thread: &ThreadId) -> bool {
        self.texts.remove(thread.as_str());
        self.keep()
    }

    fn keep(&self) -> bool {
        match (&self.store, &self.scope) {
            (Some(store), Some(scope)) => store
                .save_replies(&scope.source, &scope.review, &self.texts)
                .is_ok(),
            _ => true,
        }
    }
}
