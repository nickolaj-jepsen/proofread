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
        }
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
    line: usize,
    revision: String,
}

impl LineAnchor {
    pub fn new(side: Side, line: usize, revision: impl Into<String>) -> Self {
        Self {
            side,
            line,
            revision: revision.into(),
        }
    }

    pub fn side(&self) -> Side {
        self.side
    }

    /// The 1-based line number.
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
        line: usize,
    },
    File {
        path: String,
    },
    Outdated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedThread {
    id: ThreadId,
    location: ThreadLocation,
    comments: Vec<ThreadComment>,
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
        })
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSet {
    provider: String,
    review: ReviewId,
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
            threads,
            conversation,
            truncated,
        }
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
