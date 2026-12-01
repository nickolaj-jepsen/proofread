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
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};
use proofread_review::{
    ConversationItem, ConversationKind, Placement, SharedThread, Side, ThreadComment, ThreadId,
    ThreadLocation,
};

use crate::drafts::{DraftStore, ReplyAttempt, SavedReplies};
use crate::findings::ReviewScope;

/// The words that say, wherever a thread is read, that it is shared and where
/// it comes from.
pub(crate) fn thread_note(provider: &str) -> String {
    format!("{provider} thread")
}

/// The card's label: that it is a thread on the forge and how many comments it
/// holds. A finding's card says "Your finding".
pub(crate) fn heading(shown: &ShownThread) -> String {
    format!(
        "Thread on {} · {}",
        shown.provider,
        match shown.thread.comments().len() {
            1 => "1 comment".to_owned(),
            count => format!("{count} comments"),
        }
    )
}

/// A forge time (`2026-01-02T03:04:05Z`) as seconds since the Unix epoch, or
/// `None` for a time in another shape.
pub(crate) fn epoch_seconds(time: &str) -> Option<i64> {
    let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
    let mut parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let mut parts = clock.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970-01-01 of a proleptic Gregorian date.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted = (month + 9) % 12;
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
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
    /// A send that was started in this thread and never confirmed.
    pub(crate) unconfirmed: Option<UnconfirmedReply>,
}

/// A reply that may already be on the forge, as the thread says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UnconfirmedReply {
    pub(crate) attempt: ReplyAttempt,
    /// Whether the thread, as read now, holds a comment by the same account
    /// with exactly the words that were sent. A hint, never a settlement.
    pub(crate) looks_posted: bool,
}

impl UnconfirmedReply {
    /// The sentence that says what is not known.
    pub(crate) fn words(&self, provider: &str) -> String {
        let account = self
            .attempt
            .account
            .as_deref()
            .map_or_else(String::new, |login| format!(" as {login}"));
        format!(
            "Sent, not confirmed: it may already be on {provider}. The send was started on \
             {}{account}: {}",
            crate::coverage::describe_time(self.attempt.at),
            first_words(&self.attempt.text, 80)
        )
    }

    /// What the reviewer sees when about to send in a thread that holds one.
    pub(crate) fn warning(&self, provider: &str) -> String {
        format!(
            "An earlier send in this thread on {} was not confirmed, so that reply may already \
             be on {provider}. Sending again may post a second copy. Check the thread first.",
            crate::coverage::describe_time(self.attempt.at)
        )
    }

    /// The hint, when the thread already holds what was sent.
    pub(crate) fn hint(&self) -> Option<String> {
        let account = self.attempt.account.as_deref()?;
        self.looks_posted.then(|| {
            format!(
                "This thread now shows a comment from {account} with exactly this text; that may \
                 be it. Check, then say what you found."
            )
        })
    }
}

/// What the reviewer decides about a reply whose send was not confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplySettle {
    /// It is on the forge: release the private text; nothing is sent.
    OnForge,
    /// It is not on the forge: an ordinary unsent reply again.
    NotOnForge,
    /// Throw it away.
    Discard,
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
    let mut label = format!("{} · {}", heading(shown), shown.place());
    for comment in shown.thread.comments() {
        label.push_str(" | ");
        label.push_str(&comment_line(comment));
    }
    if let Some(outcome) = &shown.outcome {
        label.push_str(" | ");
        label.push_str(&outcome.words(&shown.provider));
    }
    if shown.selected {
        label.push_str(" | Selected thread: t moves to the next one");
    }
    if let Some(unconfirmed) = &shown.unconfirmed {
        label.push_str(" | ");
        label.push_str(&unconfirmed.words(&shown.provider));
        if let Some(hint) = unconfirmed.hint() {
            label.push_str(" | ");
            label.push_str(&hint);
        }
    } else if let Some(unsent) = &shown.unsent {
        label.push_str(&format!(
            " | Unsent reply, not on {}: {}",
            shown.provider,
            first_words(unsent, 80)
        ));
    }
    label
}

/// What a card's buttons ask for, by thread.
pub(crate) type ThreadHandler = Rc<dyn Fn(&ThreadId, &mut Window, &mut App)>;

/// What a card's way out of a not-confirmed reply asks for, by thread.
pub(crate) type SettleHandler = Rc<dyn Fn(&ThreadId, ReplySettle, &mut Window, &mut App)>;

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
    /// The threads where a send was started and never confirmed.
    attempts: BTreeMap<String, ReplyAttempt>,
}

impl Replies {
    pub(crate) fn store(&self) -> Option<DraftStore> {
        self.store.clone()
    }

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
            (Some(open), Some(wanted)) => open.key == wanted.key,
            (None, None) => true,
            _ => false,
        };
        if same {
            self.scope = scope;
            return false;
        }
        let saved = match (&self.store, &scope) {
            (Some(store), Some(scope)) => store.load_replies(&scope.key),
            _ => SavedReplies::default(),
        };
        self.texts = saved.texts;
        self.attempts = saved.attempts;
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

    /// Forget the reply to a thread, as the reply it held was posted: the text
    /// and any attempt that was never confirmed.
    pub(crate) fn clear(&mut self, thread: &ThreadId) -> bool {
        self.texts.remove(thread.as_str());
        self.attempts.remove(thread.as_str());
        self.keep()
    }

    /// The attempt to send a reply in this thread that was never confirmed.
    pub(crate) fn attempt(&self, thread: &ThreadId) -> Option<&ReplyAttempt> {
        self.attempts.get(thread.as_str())
    }

    /// Record, before the request leaves, that a send of `attempt` was started.
    /// Returns whether it reached this device: a send that cannot be recorded
    /// must not be made.
    pub(crate) fn begin_attempt(&mut self, thread: &ThreadId, attempt: ReplyAttempt) -> bool {
        let before = self.attempts.insert(thread.as_str().to_owned(), attempt);
        if self.keep() {
            return true;
        }
        match before {
            Some(before) => self.attempts.insert(thread.as_str().to_owned(), before),
            None => self.attempts.remove(thread.as_str()),
        };
        false
    }

    /// The forge refused it, so the attempt never was one: the text stays an
    /// ordinary unsent reply.
    pub(crate) fn forget_attempt(&mut self, thread: &ThreadId) -> bool {
        self.attempts.remove(thread.as_str()).is_none() || self.keep()
    }

    /// The reviewer checked and the reply is on the forge: the private text is
    /// released, and nothing is sent.
    pub(crate) fn settle_on_forge(&mut self, thread: &ThreadId) -> bool {
        self.clear(thread)
    }

    /// The reviewer checked and the reply is not on the forge: it is an
    /// ordinary unsent reply again, in the words that were sent unless the
    /// reviewer has since written others.
    pub(crate) fn settle_not_on_forge(&mut self, thread: &ThreadId) -> bool {
        if let Some(attempt) = self.attempts.remove(thread.as_str()) {
            self.texts
                .entry(thread.as_str().to_owned())
                .or_insert(attempt.text);
        }
        self.keep()
    }

    /// Throw the reply away: the text and any attempt.
    pub(crate) fn discard(&mut self, thread: &ThreadId) -> bool {
        self.clear(thread)
    }

    fn keep(&self) -> bool {
        match (&self.store, &self.scope) {
            (Some(store), Some(scope)) => store
                .save_replies(
                    &scope.key,
                    &SavedReplies {
                        texts: self.texts.clone(),
                        attempts: self.attempts.clone(),
                    },
                )
                .is_ok(),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::epoch_seconds;

    #[test]
    fn a_forge_time_is_read_as_seconds_since_the_epoch() {
        assert_eq!(epoch_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch_seconds("2000-01-01T00:00:00Z"), Some(946_684_800));
        assert_eq!(epoch_seconds("2026-01-01T00:00:00Z"), Some(1_767_225_600));
        assert_eq!(
            epoch_seconds("2026-03-01T00:00:01Z"),
            Some(1_767_225_600 + 59 * 86_400 + 1)
        );
        assert_eq!(epoch_seconds("yesterday"), None);
    }
}
