//! Shared discussion on a review: threads other people started, and the
//! conversation around them.
//!
//! A thread is a snapshot of what a forge showed at one moment. It is shared
//! feedback, kept apart from the reviewer's private draft: nothing here is a
//! finding, a finding is never a thread, and reading or answering a thread says
//! nothing about what has been read.
//!
//! A thread is identified by its provider and the id of the comment that began
//! it, so the same thread has the same identity every time it is fetched. Where
//! it sits is stated as the forge gave it: a line (with the revision it was made
//! on), a file, or the review as a whole. Whether that place is on the
//! comparison being shown is decided against the comparison, never guessed: a
//! thread whose line is not there is *outdated* and keeps its original path,
//! line and revision.
//!
//! Text is kept exactly as written. Nothing here interprets markup.

use std::sync::Arc;

use crate::comparison::Comparison;
use crate::draft::Side;
use crate::id::ReviewId;

/// The most threads one fetched discussion may hold.
pub const MAX_THREADS: usize = 600;

/// The most comments one thread may hold.
pub const MAX_THREAD_COMMENTS: usize = 200;

/// The most items of conversation and review summaries a discussion may hold.
pub const MAX_CONVERSATION: usize = 600;

/// A thread's stable identity: its provider and the comment that began it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadId(Arc<str>);

impl ThreadId {
    /// The identity of the thread `root_comment` began at `provider`.
    pub fn new(provider: &str, root_comment: &str) -> Self {
        Self(format!("{provider}/{root_comment}").into())
    }

    /// The identity from its saved text.
    pub fn from_text(text: &str) -> Self {
        Self(text.into())
    }

    /// The identity as text, stable across fetches and restarts.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ThreadId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "ThreadId({:?})", self.as_str())
    }
}

/// One comment: who wrote it, when, and what they wrote, as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadComment {
    id: String,
    author: String,
    created_at: String,
    body: String,
    url: Option<String>,
}

impl ThreadComment {
    /// A comment as the forge gave it.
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
        }
    }

    /// The forge's own id for the comment.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The author's login.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// When it was written, as the forge said (an RFC 3339 time).
    pub fn created_at(&self) -> &str {
        &self.created_at
    }

    /// Its text, exactly as written.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// The address of the comment on the forge, when it gave one.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

/// A line a thread sits on, and the revision that line is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineAnchor {
    side: Side,
    line: usize,
    revision: String,
}

impl LineAnchor {
    /// A line of one side of a revision.
    pub fn new(side: Side, line: usize, revision: impl Into<String>) -> Self {
        Self {
            side,
            line,
            revision: revision.into(),
        }
    }

    /// Which side's numbering the line counts in.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The 1-based line number.
    pub fn line(&self) -> usize {
        self.line
    }

    /// The revision the line is in.
    pub fn revision(&self) -> &str {
        &self.revision
    }
}

/// Where a thread was started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadLocation {
    /// On a line of a file. `current` is where the forge now places it, when it
    /// still can; `original` is where it was made.
    Line {
        path: String,
        current: Option<LineAnchor>,
        original: LineAnchor,
    },
    /// On a file as a whole.
    File { path: String },
}

/// Where a thread stands against the comparison being read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    /// On this line of this file of the comparison.
    Line {
        path: String,
        side: Side,
        line: usize,
    },
    /// On this file, which the comparison changes.
    File { path: String },
    /// Not on the comparison: its file or line is not in what is shown.
    Outdated,
}

/// One thread other people started: a root comment and the replies after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedThread {
    id: ThreadId,
    location: ThreadLocation,
    comments: Vec<ThreadComment>,
}

impl SharedThread {
    /// A thread of at least one comment.
    pub fn new(
        id: ThreadId,
        location: ThreadLocation,
        comments: Vec<ThreadComment>,
    ) -> Option<Self> {
        (!comments.is_empty()).then_some(Self {
            id,
            location,
            comments,
        })
    }

    /// Its stable identity.
    pub fn id(&self) -> &ThreadId {
        &self.id
    }

    /// Where it was started.
    pub fn location(&self) -> &ThreadLocation {
        &self.location
    }

    /// The comment that began it.
    pub fn root(&self) -> &ThreadComment {
        &self.comments[0]
    }

    /// Every comment, oldest first.
    pub fn comments(&self) -> &[ThreadComment] {
        &self.comments
    }

    /// The file it is about.
    pub fn path(&self) -> &str {
        match &self.location {
            ThreadLocation::Line { path, .. } | ThreadLocation::File { path } => path,
        }
    }

    /// Adds a comment that was just published to this thread.
    pub fn push(&mut self, comment: ThreadComment) {
        if self.comments.len() < MAX_THREAD_COMMENTS
            && self.comments.iter().all(|kept| kept.id != comment.id)
        {
            self.comments.push(comment);
        }
    }

    /// Where this thread stands on `comparison`, read at `head_revision`.
    ///
    /// A line thread is on the comparison when the forge anchors it to the
    /// head being read (or, failing that, when it was made on that head) and
    /// the file is one the comparison changes. Anything else is outdated.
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
                    line: anchor.line,
                }),
            _ => Placement::Outdated,
        }
    }
}

/// What one piece of the pull-request conversation is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversationKind {
    /// A comment on the review as a whole.
    Comment,
    /// A submitted review's summary, with the state it was submitted in.
    Summary { state: String },
}

/// One item of conversation on the review as a whole, read-only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationItem {
    kind: ConversationKind,
    comment: ThreadComment,
}

impl ConversationItem {
    /// An item of conversation.
    pub fn new(kind: ConversationKind, comment: ThreadComment) -> Self {
        Self { kind, comment }
    }

    /// What it is.
    pub fn kind(&self) -> &ConversationKind {
        &self.kind
    }

    /// Who wrote it, when, and what.
    pub fn comment(&self) -> &ThreadComment {
        &self.comment
    }
}

/// Which parts of the discussion were cut off by the fetch's bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Truncation {
    /// Review-comment threads were cut off.
    pub threads: bool,
    /// Conversation comments were cut off.
    pub conversation: bool,
    /// Review summaries were cut off.
    pub summaries: bool,
}

impl Truncation {
    /// Whether anything was cut off.
    pub fn any(self) -> bool {
        self.threads || self.conversation || self.summaries
    }
}

/// A review's shared discussion, as fetched at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSet {
    provider: String,
    review: ReviewId,
    threads: Vec<SharedThread>,
    conversation: Vec<ConversationItem>,
    truncated: Truncation,
}

impl ThreadSet {
    /// A fetched discussion of `review`.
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
            threads,
            conversation,
            truncated,
        }
    }

    /// The provider that supplied it.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// The review it belongs to.
    pub fn review(&self) -> &ReviewId {
        &self.review
    }

    /// Every thread, in the order the forge listed their first comments.
    pub fn threads(&self) -> &[SharedThread] {
        &self.threads
    }

    /// One thread by identity.
    pub fn thread(&self, id: &ThreadId) -> Option<&SharedThread> {
        self.threads.iter().find(|thread| thread.id() == id)
    }

    /// Mutable access to one thread, to add a reply the forge accepted.
    pub fn thread_mut(&mut self, id: &ThreadId) -> Option<&mut SharedThread> {
        self.threads.iter_mut().find(|thread| thread.id() == id)
    }

    /// The comments on the review as a whole and review summaries.
    pub fn conversation(&self) -> &[ConversationItem] {
        &self.conversation
    }

    /// What the fetch's bound cut off.
    pub fn truncated(&self) -> Truncation {
        self.truncated
    }

    /// Whether there is nothing at all to show.
    pub fn is_empty(&self) -> bool {
        self.threads.is_empty() && self.conversation.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::{ChangedFile, Content, FileSide, Snapshot};
    use crate::id::{ComparisonId, FileId, SnapshotId};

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
        // The pull request moved on and the forge anchors the thread to the new
        // head, but the reviewer is reading the head it was made on.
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
    fn a_published_reply_joins_its_thread_once() {
        let mut thread = line_thread(None, LineAnchor::new(Side::Modified, 2, HEAD), "src/lib.rs");
        thread.push(comment("2000"));
        thread.push(comment("2000"));
        assert_eq!(thread.comments().len(), 2);
    }
}
