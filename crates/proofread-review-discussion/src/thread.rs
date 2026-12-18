use std::sync::Arc;

use proofread_comparison::{Comparison, Side};
use proofread_review_id::ReviewId;

pub const MAX_THREADS: usize = 600;

pub const MAX_THREAD_COMMENTS: usize = 200;

pub const MAX_CONVERSATION: usize = 600;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadId(Arc<str>);

impl ThreadId {
    pub fn new(provider: &str, root_comment: &str) -> Self {
        Self(format!("{provider}/{root_comment}").into())
    }

    pub fn from_text(text: &str) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ThreadId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "ThreadId({:?})", self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadComment {
    id: String,
    author: String,
    created_at: String,
    body: String,
    url: Option<String>,
    handle: Option<String>,
    edited: bool,
    may_react: bool,
    reactions: Vec<Reaction>,
}

/// One kind of reaction on a comment, with who gave it. A kind nobody gave is
/// not carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    /// The forge's own name of the reaction.
    pub key: String,
    pub count: usize,
    /// Whether the connected account gave it.
    pub mine: bool,
    /// Some of those who gave it; there may be fewer names than `count`.
    pub names: Vec<String>,
}

impl ThreadComment {
    pub fn new(
        id: impl Into<String>,
        author: impl Into<String>,
        created_at: impl Into<String>,
        body: impl Into<String>,
        url: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            author: author.into(),
            created_at: created_at.into(),
            body: body.into(),
            url,
            handle: None,
            edited: false,
            may_react: false,
            reactions: Vec::new(),
        }
    }

    /// The forge's own name for the comment in a change to it.
    pub fn with_handle(mut self, handle: Option<String>) -> Self {
        self.handle = handle;
        self
    }

    pub fn with_edited(mut self, edited: bool) -> Self {
        self.edited = edited;
        self
    }

    pub fn with_reactions(mut self, reactions: Vec<Reaction>, may_react: bool) -> Self {
        self.reactions = reactions;
        self.may_react = may_react;
        self
    }

    pub fn handle(&self) -> Option<&str> {
        self.handle.as_deref()
    }

    pub fn is_edited(&self) -> bool {
        self.edited
    }

    /// Whether the forge said the connected account may react to it.
    pub fn may_react(&self) -> bool {
        self.may_react
    }

    pub fn reactions(&self) -> &[Reaction] {
        &self.reactions
    }

    pub fn set_reactions(&mut self, reactions: Vec<Reaction>) {
        self.reactions = reactions;
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    /// When it was written, as the forge said (an RFC 3339 time).
    pub fn created_at(&self) -> &str {
        &self.created_at
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineAnchor {
    side: Side,
    start: Option<usize>,
    line: usize,
    revision: String,
}

impl LineAnchor {
    pub fn new(side: Side, line: usize, revision: impl Into<String>) -> Self {
        Self {
            side,
            start: None,
            line,
            revision: revision.into(),
        }
    }

    /// The first of several lines the thread is about. A start that is not
    /// before the line says nothing and is left out.
    pub fn with_start(mut self, start: Option<usize>) -> Self {
        self.start = start.filter(|start| *start >= 1 && *start < self.line);
        self
    }

    pub fn start(&self) -> Option<usize> {
        self.start
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// The 1-based line number; of several lines, the last.
    pub fn line(&self) -> usize {
        self.line
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadLocation {
    Line {
        path: String,
        current: Option<LineAnchor>,
        original: LineAnchor,
    },
    File {
        path: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    Line {
        path: String,
        side: Side,
        /// The first of several lines, where the thread is about more than one.
        start: Option<usize>,
        line: usize,
    },
    File {
        path: String,
    },
    Outdated,
}

/// What the forge said about whether a thread is resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadState {
    /// The forge's own name for the thread in a change to it.
    pub handle: String,
    pub resolved: bool,
    pub by: Option<String>,
    /// Whether the connected account may change it.
    pub may_change: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedThread {
    id: ThreadId,
    location: ThreadLocation,
    comments: Vec<ThreadComment>,
    state: Option<ThreadState>,
}

impl SharedThread {
    pub fn new(
        id: ThreadId,
        location: ThreadLocation,
        comments: Vec<ThreadComment>,
    ) -> Option<Self> {
        (!comments.is_empty()).then_some(Self {
            id,
            location,
            comments,
            state: None,
        })
    }

    pub fn with_state(mut self, state: Option<ThreadState>) -> Self {
        self.state = state;
        self
    }

    pub fn set_state(&mut self, state: ThreadState) {
        self.state = Some(state);
    }

    /// `None` when it is not known, which is not the same as unresolved: the
    /// forge says it only to an account.
    pub fn state(&self) -> Option<&ThreadState> {
        self.state.as_ref()
    }

    pub fn is_resolved(&self) -> bool {
        self.state.as_ref().is_some_and(|state| state.resolved)
    }

    pub fn comment_mut(&mut self, id: &str) -> Option<&mut ThreadComment> {
        self.comments.iter_mut().find(|comment| comment.id == id)
    }

    pub fn id(&self) -> &ThreadId {
        &self.id
    }

    pub fn location(&self) -> &ThreadLocation {
        &self.location
    }

    pub fn root(&self) -> &ThreadComment {
        &self.comments[0]
    }

    pub fn comments(&self) -> &[ThreadComment] {
        &self.comments
    }

    pub fn path(&self) -> &str {
        match &self.location {
            ThreadLocation::Line { path, .. } | ThreadLocation::File { path } => path,
        }
    }

    pub fn push(&mut self, comment: ThreadComment) {
        if self.comments.len() < MAX_THREAD_COMMENTS
            && self.comments.iter().all(|kept| kept.id != comment.id)
        {
            self.comments.push(comment);
        }
    }

    pub fn placement(&self, comparison: &Comparison, head_revision: &str) -> Placement {
        let changed = |path: &str| comparison.files().iter().any(|file| file.path() == path);
        match &self.location {
            ThreadLocation::File { path } if changed(path) => {
                Placement::File { path: path.clone() }
            }
            ThreadLocation::Line {
                path,
                current,
                original,
            } if changed(path) => [current.as_ref(), Some(original)]
                .into_iter()
                .flatten()
                .find(|anchor| anchor.revision == head_revision)
                .map_or(Placement::Outdated, |anchor| Placement::Line {
                    path: path.clone(),
                    side: anchor.side,
                    start: anchor.start,
                    line: anchor.line,
                }),
            _ => Placement::Outdated,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversationKind {
    Comment,
    Summary { state: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationItem {
    kind: ConversationKind,
    comment: ThreadComment,
}

impl ConversationItem {
    pub fn new(kind: ConversationKind, comment: ThreadComment) -> Self {
        Self { kind, comment }
    }

    pub fn kind(&self) -> &ConversationKind {
        &self.kind
    }

    pub fn comment(&self) -> &ThreadComment {
        &self.comment
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Truncation {
    pub threads: bool,
    pub conversation: bool,
    pub summaries: bool,
}

impl Truncation {
    pub fn any(self) -> bool {
        self.threads || self.conversation || self.summaries
    }
}

/// How many threads there are, and how many of them are unresolved. That is
/// `None` while the state of any of them is not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadCount {
    pub total: usize,
    pub unresolved: Option<usize>,
}

impl ThreadCount {
    pub fn of<'a>(threads: impl IntoIterator<Item = &'a SharedThread>) -> Self {
        let mut total = 0;
        let mut unresolved = Some(0);
        for thread in threads {
            total += 1;
            unresolved = unresolved
                .zip(thread.state())
                .map(|(count, state)| count + usize::from(!state.resolved));
        }
        Self { total, unresolved }
    }

    /// The number to show where there is room for one: the threads that are
    /// left, or all of them while that is not known.
    pub fn left(self) -> usize {
        self.unresolved.unwrap_or(self.total)
    }

    /// The count in words, such as "3 of 4 threads unresolved". `kind` is what
    /// goes before "threads", such as "GitHub ".
    pub fn words(self, kind: &str) -> String {
        let noun = if self.total == 1 { "thread" } else { "threads" };
        match (self.unresolved, self.total) {
            (None, total) | (Some(_), total @ 0) => format!("{total} {kind}{noun}"),
            (Some(0), total) => format!("{total} {kind}{noun}, resolved"),
            (Some(open), total) if open == total => format!("{total} unresolved {kind}{noun}"),
            (Some(open), total) => format!("{open} of {total} {kind}{noun} unresolved"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSet {
    provider: String,
    review: ReviewId,
    author: Option<String>,
    threads: Vec<SharedThread>,
    conversation: Vec<ConversationItem>,
    truncated: Truncation,
}

impl ThreadSet {
    pub fn new(
        provider: impl Into<String>,
        review: ReviewId,
        threads: Vec<SharedThread>,
        conversation: Vec<ConversationItem>,
        truncated: Truncation,
    ) -> Self {
        Self {
            provider: provider.into(),
            review,
            author: None,
            threads,
            conversation,
            truncated,
        }
    }

    /// Who opened the review.
    pub fn with_author(mut self, author: Option<String>) -> Self {
        self.author = author;
        self
    }

    pub fn author(&self) -> Option<&str> {
        self.author.as_deref()
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn review(&self) -> &ReviewId {
        &self.review
    }

    pub fn threads(&self) -> &[SharedThread] {
        &self.threads
    }

    pub fn thread(&self, id: &ThreadId) -> Option<&SharedThread> {
        self.threads.iter().find(|thread| thread.id() == id)
    }

    pub fn thread_mut(&mut self, id: &ThreadId) -> Option<&mut SharedThread> {
        self.threads.iter_mut().find(|thread| thread.id() == id)
    }

    pub fn conversation(&self) -> &[ConversationItem] {
        &self.conversation
    }

    pub fn truncated(&self) -> Truncation {
        self.truncated
    }

    pub fn is_empty(&self) -> bool {
        self.threads.is_empty() && self.conversation.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_comparison::{
        ChangedFile, ComparisonId, Content, FileId, FileSide, Snapshot, SnapshotId,
    };

    const HEAD: &str = "9f8e7d6c";
    const OLD_HEAD: &str = "1111aaaa";

    fn comparison() -> Comparison {
        let side = |text: &str| FileSide::present("src/lib.rs", Content::text(text));
        Comparison::new(
            ComparisonId::new("pr"),
            Snapshot::new(SnapshotId::new("base"), "base"),
            Snapshot::new(SnapshotId::new("head"), "head"),
            [ChangedFile::new(
                FileId::new("src/lib.rs"),
                side("a\n"),
                side("a\nb\n"),
            )],
        )
    }

    fn comment(id: &str) -> ThreadComment {
        ThreadComment::new(id, "ada", "2026-01-02T03:04:05Z", "Why?", None)
    }

    fn line_thread(current: Option<LineAnchor>, original: LineAnchor, path: &str) -> SharedThread {
        SharedThread::new(
            ThreadId::new("github", "1001"),
            ThreadLocation::Line {
                path: path.to_owned(),
                current,
                original,
            },
            vec![comment("1001")],
        )
        .expect("one comment")
    }

    #[test]
    fn a_thread_keeps_its_identity_across_fetches() {
        assert_eq!(ThreadId::new("github", "1001").as_str(), "github/1001");
        assert_eq!(
            ThreadId::new("github", "1001"),
            ThreadId::from_text("github/1001")
        );
        assert_ne!(
            ThreadId::new("github", "1001"),
            ThreadId::new("github", "1002")
        );
    }

    #[test]
    fn a_thread_anchored_to_the_head_being_read_is_on_its_line() {
        let thread = line_thread(
            Some(LineAnchor::new(Side::Modified, 2, HEAD)),
            LineAnchor::new(Side::Modified, 2, HEAD),
            "src/lib.rs",
        );
        assert_eq!(
            thread.placement(&comparison(), HEAD),
            Placement::Line {
                path: "src/lib.rs".to_owned(),
                side: Side::Modified,
                start: None,
                line: 2
            }
        );
    }

    #[test]
    fn a_thread_the_forge_no_longer_places_is_outdated_not_pinned_to_a_guess() {
        let thread = line_thread(
            None,
            LineAnchor::new(Side::Modified, 2, OLD_HEAD),
            "src/lib.rs",
        );
        assert_eq!(thread.placement(&comparison(), HEAD), Placement::Outdated);
    }

    #[test]
    fn a_thread_on_a_file_the_comparison_does_not_change_is_outdated() {
        let thread = line_thread(
            Some(LineAnchor::new(Side::Modified, 2, HEAD)),
            LineAnchor::new(Side::Modified, 2, HEAD),
            "src/gone.rs",
        );
        assert_eq!(thread.placement(&comparison(), HEAD), Placement::Outdated);
    }

    #[test]
    fn a_thread_made_on_the_head_being_read_stays_on_its_original_line() {
        let thread = line_thread(
            Some(LineAnchor::new(Side::Modified, 9, "newer")),
            LineAnchor::new(Side::Modified, 2, HEAD),
            "src/lib.rs",
        );
        assert_eq!(
            thread.placement(&comparison(), HEAD),
            Placement::Line {
                path: "src/lib.rs".to_owned(),
                side: Side::Modified,
                start: None,
                line: 2
            }
        );
    }

    #[test]
    fn a_file_thread_is_on_its_file_only_when_the_comparison_changes_it() {
        let on = SharedThread::new(
            ThreadId::new("github", "7"),
            ThreadLocation::File {
                path: "src/lib.rs".to_owned(),
            },
            vec![comment("7")],
        )
        .unwrap();
        assert_eq!(
            on.placement(&comparison(), HEAD),
            Placement::File {
                path: "src/lib.rs".to_owned()
            }
        );
        let off = SharedThread::new(
            ThreadId::new("github", "8"),
            ThreadLocation::File {
                path: "other.rs".to_owned(),
            },
            vec![comment("8")],
        )
        .unwrap();
        assert_eq!(off.placement(&comparison(), HEAD), Placement::Outdated);
    }

    #[test]
    fn a_thread_about_several_lines_is_placed_with_the_first_of_them() {
        let lines = |start| LineAnchor::new(Side::Modified, 5, HEAD).with_start(start);
        let placed = |start| {
            line_thread(Some(lines(start)), lines(start), "src/lib.rs")
                .placement(&comparison(), HEAD)
        };
        assert!(matches!(
            placed(Some(3)),
            Placement::Line {
                start: Some(3),
                line: 5,
                ..
            }
        ));
        for meaningless in [Some(5), Some(9), Some(0), None] {
            assert!(
                matches!(placed(meaningless), Placement::Line { start: None, .. }),
                "{meaningless:?}"
            );
        }
    }

    #[test]
    fn a_thread_with_no_state_is_not_known_rather_than_unresolved() {
        let thread = line_thread(None, LineAnchor::new(Side::Modified, 2, HEAD), "src/lib.rs");
        assert_eq!(thread.state(), None);
        assert!(!thread.is_resolved());
        let resolved = thread.with_state(Some(ThreadState {
            handle: "T1".to_owned(),
            resolved: true,
            by: Some("ada".to_owned()),
            may_change: true,
        }));
        assert!(resolved.is_resolved());
    }

    #[test]
    fn a_published_reply_joins_its_thread_once() {
        let mut thread = line_thread(None, LineAnchor::new(Side::Modified, 2, HEAD), "src/lib.rs");
        thread.push(comment("2000"));
        thread.push(comment("2000"));
        assert_eq!(thread.comments().len(), 2);
    }

    #[test]
    fn threads_are_counted_by_what_is_left_once_every_state_is_known() {
        let thread = |resolved: Option<bool>| {
            SharedThread::new(
                ThreadId::new("github", "1"),
                ThreadLocation::File {
                    path: "a.rs".to_owned(),
                },
                vec![ThreadComment::new("1", "ada", "", "words", None)],
            )
            .unwrap()
            .with_state(resolved.map(|resolved| ThreadState {
                handle: "T".to_owned(),
                resolved,
                by: None,
                may_change: true,
            }))
        };
        for (states, left, words) in [
            (vec![], 0, "0 GitHub threads"),
            (vec![None], 1, "1 GitHub thread"),
            (vec![Some(true), None], 2, "2 GitHub threads"),
            (vec![Some(false)], 1, "1 unresolved GitHub thread"),
            (vec![Some(true)], 0, "1 GitHub thread, resolved"),
            (
                vec![Some(false), Some(true), Some(false)],
                2,
                "2 of 3 GitHub threads unresolved",
            ),
        ] {
            let threads: Vec<_> = states.iter().copied().map(thread).collect();
            let count = ThreadCount::of(&threads);
            assert_eq!(
                (count.left(), count.words("GitHub ").as_str()),
                (left, words)
            );
        }
    }
}
