use proofread_comparison::short_revision;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};
use proofread_comparison::Side;
use proofread_review_discussion::{
    ConversationItem, ConversationKind, Placement, SharedThread, ThreadComment, ThreadCount,
    ThreadId, ThreadLocation,
};
use proofread_ui_text::comment_body;

pub fn thread_note(provider: &str) -> String {
    format!("{provider} thread")
}

pub fn comment_count(thread: &SharedThread) -> String {
    match thread.comments().len() {
        1 => "1 comment".to_owned(),
        count => format!("{count} comments"),
    }
}

/// The lines a thread about several of them is on, in this review or where it
/// was written.
fn line_range(shown: &ShownThread) -> Option<(usize, usize)> {
    match (&shown.placement, shown.thread.location()) {
        (Placement::Line { start, line, .. }, _) => start.map(|start| (start, *line)),
        (Placement::Outdated, ThreadLocation::Line { original, .. }) => {
            original.start().map(|start| (start, original.line()))
        }
        _ => None,
    }
}

pub fn heading(shown: &ShownThread) -> String {
    let mut words = String::new();
    if let Some(by) = shown.resolved_words() {
        words.push_str(&format!("{by} · "));
    }
    words.push_str(&format!("Thread on {}", shown.provider));
    if let Some((start, end)) = line_range(shown) {
        words.push_str(&format!(" · lines {start}–{end}"));
    }
    words.push_str(&format!(" · {}", comment_count(&shown.thread)));
    words
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyOutcome {
    Sent,
    NotPosted(String),
    Unknown(String),
    NotPrepared(String),
}

impl ReplyOutcome {
    pub fn words(&self, provider: &str) -> String {
        match self {
            Self::Sent => format!("Reply sent to {provider}. It is now part of this thread."),
            Self::NotPosted(why) => format!("Reply NOT posted. {why} Your text is kept."),
            Self::Unknown(why) => format!(
                "Reply NOT confirmed. {why} Read the threads again to check whether it arrived. \
                 Your text is kept."
            ),
            Self::NotPrepared(why) => {
                format!("Reply NOT posted: nothing was sent. {why} Your text is kept.")
            }
        }
    }
}

/// A reaction the forge takes: its own name for it, the sign that is drawn and
/// what it is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionOffer {
    pub key: String,
    pub sign: String,
    pub name: String,
}

/// A change the reviewer asked for that the forge did not make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub why: String,
    /// Whether another account, or more access for this one, is what helps.
    pub needs_account: bool,
    /// What to say when it is dismissed.
    pub about: ThreadAsk,
}

/// What a card asks for about its thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadAsk {
    Resolve(bool),
    React {
        comment: String,
        key: String,
        add: bool,
    },
    /// Begin a reply with this comment's words quoted.
    Quote(String),
    /// Whether posting the reply resolves the thread too.
    AlsoResolve(bool),
    Dismiss(Box<ThreadAsk>),
    /// An account the forge takes a change from.
    Connect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownThread {
    pub thread: SharedThread,
    pub placement: Placement,
    pub unsent: Option<String>,
    pub outcome: Option<ReplyOutcome>,
    pub selected: bool,
    pub replyable: bool,
    pub reply_unsupported: Option<String>,
    pub provider: String,
    pub unconfirmed: Option<UnconfirmedReply>,
    /// Who opened the review.
    pub author: Option<String>,
    /// Whether the thread can be resolved, or unresolved, from here.
    pub may_resolve: bool,
    /// Asked for and not answered yet: whether it will be resolved.
    pub resolving: Option<bool>,
    pub reactions: Rc<Vec<ReactionOffer>>,
    /// Reactions asked for and not answered yet, by comment and key.
    pub reacting: Vec<(String, String)>,
    pub notices: Vec<Notice>,
    /// The lines the thread is about, as they are in the review: what a
    /// suggestion in it would replace.
    pub lines: Option<Rc<Vec<String>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnconfirmedReply {
    /// When the send was started, in seconds since the Unix epoch.
    pub started_at: u64,
    pub account: Option<String>,
    pub text: String,
    pub looks_posted: bool,
}

impl UnconfirmedReply {
    pub fn words(&self, provider: &str) -> String {
        let account = self
            .account
            .as_deref()
            .map_or_else(String::new, |login| format!(" as {login}"));
        format!(
            "Sent, not confirmed: it may already be on {provider}. The send was started on \
             {}{account}: {}",
            proofread_clock::describe_time(self.started_at),
            first_words(&self.text, 80)
        )
    }

    pub fn warning(&self, provider: &str) -> String {
        format!(
            "An earlier send in this thread on {} was not confirmed, so that reply may already \
             be on {provider}. Sending again may post a second copy. Check the thread first.",
            proofread_clock::describe_time(self.started_at)
        )
    }

    pub(crate) fn hint(&self) -> Option<String> {
        let account = self.account.as_deref()?;
        self.looks_posted.then(|| {
            format!(
                "This thread now shows a comment from {account} with exactly this text; that may \
                 be it. Check, then say what you found."
            )
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplySettle {
    OnForge,
    NotOnForge,
    Discard,
}

impl ShownThread {
    fn resolved_words(&self) -> Option<String> {
        let state = self.thread.state().filter(|state| state.resolved)?;
        Some(match &state.by {
            Some(by) => format!("Resolved by {by}"),
            None => "Resolved".to_owned(),
        })
    }

    /// Whether the thread holds something the reviewer must not lose sight of,
    /// so it is never folded away.
    pub fn needs_eyes(&self) -> bool {
        self.unconfirmed.is_some()
            || !self.notices.is_empty()
            || self
                .outcome
                .as_ref()
                .is_some_and(|outcome| *outcome != ReplyOutcome::Sent)
    }

    pub fn place(&self) -> String {
        place_words(&self.thread, &self.placement)
    }

    pub fn shown_path(&self) -> Option<&str> {
        match &self.placement {
            Placement::Line { path, .. } | Placement::File { path } => Some(path),
            Placement::Outdated => None,
        }
    }
}

fn lines_words(start: Option<usize>, line: usize) -> String {
    match start {
        Some(start) => format!("lines {start}–{line}"),
        None => format!("line {line}"),
    }
}

pub fn place_words(thread: &SharedThread, placement: &Placement) -> String {
    match (placement, thread.location()) {
        (
            Placement::Line {
                path,
                side,
                start,
                line,
            },
            _,
        ) => format!(
            "{} of {path} ({} side)",
            lines_words(*start, *line),
            side_word(*side)
        ),
        (Placement::File { path }, _) => format!("file {path} (file-level)"),
        (Placement::Outdated, ThreadLocation::Line { path, original, .. }) => format!(
            "outdated: {} of {path} ({} side), made on revision {}",
            lines_words(original.start(), original.line()),
            side_word(original.side()),
            short_revision(original.revision())
        ),
        (Placement::Outdated, ThreadLocation::File { path }) => {
            format!("outdated: file {path} (file-level), not in this comparison")
        }
    }
}

pub fn place_short(thread: &SharedThread, placement: &Placement) -> String {
    match (placement, thread.location()) {
        (Placement::Line { path, line, .. }, _) => format!("{path}:{line}"),
        (Placement::File { path }, _) => format!("{path} (whole file)"),
        (Placement::Outdated, ThreadLocation::Line { path, original, .. }) => format!(
            "{path}:{} written on revision {}",
            original.line(),
            short_revision(original.revision())
        ),
        (Placement::Outdated, ThreadLocation::File { path }) => format!("{path} (whole file)"),
    }
}

fn side_word(side: Side) -> &'static str {
    match side {
        Side::Original => "original",
        Side::Modified => "modified",
    }
}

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

pub fn count_phrase(count: ThreadCount, provider: &str) -> String {
    count.words(&format!("{provider} "))
}

/// What a comment says, shortened to one line.
pub fn first_words(text: &str, limit: usize) -> String {
    proofread_ui_text::excerpt(text, limit)
}

pub(crate) fn comment_line(comment: &ThreadComment) -> String {
    format!(
        "{} ({}{}): {}",
        comment.author(),
        time_words(comment.created_at()),
        if comment.is_edited() { ", edited" } else { "" },
        comment.body()
    )
}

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
    for notice in &shown.notices {
        label.push_str(&format!(" | {}: {}", notice.title, notice.why));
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

pub type AskHandler = Rc<dyn Fn(&ThreadId, ThreadAsk, &mut Window, &mut App)>;

pub type ThreadHandler = Rc<dyn Fn(&ThreadId, &mut Window, &mut App)>;

pub type SettleHandler = Rc<dyn Fn(&ThreadId, ReplySettle, &mut Window, &mut App)>;

pub type ToggleHandler = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn conversation_row(item: &ConversationItem, index: usize, cx: &App) -> AnyElement {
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
        .px(proofread_theme::INSET)
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .text_size(proofread_theme::SMALL)
        .child(
            div()
                .flex()
                .gap_2()
                .text_color(theme.muted_foreground)
                .child(what)
                .child(div().font_medium().child(comment.author().to_owned()))
                .child(time_words(comment.created_at())),
        )
        .child(div().min_w_0().child(comment_body(
            ElementId::Name(format!("proofread-conversation-body/{index}").into()),
            comment.body(),
        )))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{epoch_seconds, place_short};
    use proofread_comparison::Side;
    use proofread_review_discussion::{
        LineAnchor, Placement, SharedThread, ThreadComment, ThreadId, ThreadLocation,
    };

    const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a099887766";

    fn thread(location: ThreadLocation) -> SharedThread {
        SharedThread::new(
            ThreadId::new("github", "1001"),
            location,
            vec![ThreadComment::new(
                "1001",
                "grace",
                "2026-01-02T03:04:05Z",
                "Why two readers here?",
                None,
            )],
        )
        .expect("a thread with one comment")
    }

    fn on_line(path: &str, line: usize) -> ThreadLocation {
        ThreadLocation::Line {
            path: path.to_owned(),
            current: Some(LineAnchor::new(Side::Modified, line, HEAD)),
            original: LineAnchor::new(Side::Modified, line, HEAD),
        }
    }

    #[test]
    fn a_thread_is_named_compactly_by_its_file_and_line() {
        assert_eq!(
            place_short(
                &thread(on_line("src/reader.rs", 4)),
                &Placement::Line {
                    path: "src/reader.rs".to_owned(),
                    side: Side::Modified,
                    start: None,
                    line: 4,
                },
            ),
            "src/reader.rs:4"
        );
        assert_eq!(
            place_short(
                &thread(ThreadLocation::File {
                    path: "docs/notes.md".to_owned(),
                }),
                &Placement::File {
                    path: "docs/notes.md".to_owned(),
                },
            ),
            "docs/notes.md (whole file)"
        );
        let outdated = place_short(&thread(on_line("src/reader.rs", 4)), &Placement::Outdated);
        assert!(
            outdated.starts_with("src/reader.rs:4 written on revision "),
            "{outdated}"
        );
    }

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
