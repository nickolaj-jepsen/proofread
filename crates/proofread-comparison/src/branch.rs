//! An aggregate branch comparison: a target and a feature revision, pinned.
//!
//! Reviewing a branch means reading what it proposes as one change, not a
//! series of commits. This module is the source-neutral model of that: which
//! two revisions were chosen, which mode turned them into a baseline, and the
//! [`Comparison`] that results. It names no repository, so a local Git read, a
//! forge's pull request, or a plugin can supply the same shape and the
//! workspace presents it through the same reader.

use crate::{BranchComparisonMode, Comparison, short_revision};

/// One side of a branch comparison, pinned to the revision it named when it
/// was chosen.
///
/// The name is the label a reader recognises (`main`, `origin/topic`); the id
/// is what the side means. Later reads use the id, so a branch that moves
/// while a reviewer is reading does not move the text in front of them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PinnedRevision {
    name: String,
    id: String,
}

impl PinnedRevision {
    /// Pins `name` to the full revision `id` it resolved to.
    pub fn new(name: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            id: id.into(),
        }
    }

    /// The label the reviewer chose the revision by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The full revision identity this side is pinned to.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The abbreviated identity, as a reader recognises a revision.
    pub fn short_id(&self) -> String {
        short_revision(&self.id)
    }
}

/// One commit of the feature: what a reader needs to recognise it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchCommit {
    id: String,
    subject: String,
    author: String,
    authored_seconds: i64,
}

impl BranchCommit {
    /// Describes one commit of the feature by its full identity, subject,
    /// author and the time it was authored, in seconds since the Unix epoch.
    pub fn new(
        id: impl Into<String>,
        subject: impl Into<String>,
        author: impl Into<String>,
        authored_seconds: i64,
    ) -> Self {
        Self {
            id: id.into(),
            subject: subject.into(),
            author: author.into(),
            authored_seconds,
        }
    }

    /// When the commit was authored, in seconds since the Unix epoch.
    pub fn authored_seconds(&self) -> i64 {
        self.authored_seconds
    }

    /// The full revision identity.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The abbreviated identity, as a reader recognises a revision.
    pub fn short_id(&self) -> String {
        short_revision(&self.id)
    }

    /// The commit's first message line.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Who wrote the commit.
    pub fn author(&self) -> &str {
        &self.author
    }
}

/// A target and a feature revision with the comparison they produce.
///
/// Its serialized form is read through [`Self::new`], so a merge-base
/// comparison without a merge base is refused there too.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "BranchComparisonFields")]
pub struct BranchComparison {
    base: PinnedRevision,
    head: PinnedRevision,
    merge_base: Option<String>,
    mode: BranchComparisonMode,
    comparison: Comparison,
    commits: Vec<BranchCommit>,
    commits_truncated: bool,
}

/// A [`BranchComparison`]'s fields as they are read, before they are checked.
#[derive(serde::Deserialize)]
struct BranchComparisonFields {
    base: PinnedRevision,
    head: PinnedRevision,
    merge_base: Option<String>,
    mode: BranchComparisonMode,
    comparison: Comparison,
    commits: Vec<BranchCommit>,
    commits_truncated: bool,
}

impl TryFrom<BranchComparisonFields> for BranchComparison {
    type Error = &'static str;

    fn try_from(fields: BranchComparisonFields) -> Result<Self, Self::Error> {
        Self::new(
            fields.base,
            fields.head,
            fields.merge_base,
            fields.mode,
            fields.comparison,
        )
        .map(|branch| branch.with_commits(fields.commits, fields.commits_truncated))
        .ok_or("a merge-base branch comparison names no merge base")
    }
}

impl BranchComparison {
    /// Creates a branch comparison from its two pinned sides, the merge base
    /// the source resolved, the mode, and the comparison that mode produced.
    ///
    /// Returns `None` for [`BranchComparisonMode::MergeBase`] without a merge
    /// base: that mode has no baseline to name, and a comparison claiming one
    /// would misstate what the reviewer is reading.
    pub fn new(
        base: PinnedRevision,
        head: PinnedRevision,
        merge_base: Option<String>,
        mode: BranchComparisonMode,
        comparison: Comparison,
    ) -> Option<Self> {
        if mode == BranchComparisonMode::MergeBase && merge_base.is_none() {
            return None;
        }
        Some(Self {
            base,
            head,
            merge_base,
            mode,
            comparison,
            commits: Vec::new(),
            commits_truncated: false,
        })
    }

    /// Names the feature's own commits, newest first: what it added since it
    /// left the target.
    ///
    /// `truncated` says the source stopped listing before the last one, so a
    /// reader is never told a longer history is the whole of it.
    pub fn with_commits(mut self, commits: Vec<BranchCommit>, truncated: bool) -> Self {
        self.commits = commits;
        self.commits_truncated = truncated;
        self
    }

    /// The feature's own commits, newest first.
    pub fn commits(&self) -> &[BranchCommit] {
        &self.commits
    }

    /// Whether more commits exist than [`Self::commits`] lists.
    pub fn commits_truncated(&self) -> bool {
        self.commits_truncated
    }

    /// The target revision.
    pub fn base(&self) -> &PinnedRevision {
        &self.base
    }

    /// The feature revision.
    pub fn head(&self) -> &PinnedRevision {
        &self.head
    }

    /// The common ancestor of both sides, when they share one.
    ///
    /// It is reported in either mode: tip-to-tip does not start there, but it
    /// is the context that explains how far the sides have diverged.
    pub fn merge_base(&self) -> Option<&str> {
        self.merge_base.as_deref()
    }

    /// Which mode produced the comparison.
    pub fn mode(&self) -> BranchComparisonMode {
        self.mode
    }

    /// The revision the comparison's original side represents.
    pub fn effective_base(&self) -> &str {
        match self.mode {
            BranchComparisonMode::MergeBase => {
                self.merge_base.as_deref().unwrap_or_else(|| self.base.id())
            }
            BranchComparisonMode::TipToTip => self.base.id(),
        }
    }

    /// The abbreviated form of [`Self::effective_base`].
    pub fn effective_base_short(&self) -> String {
        short_revision(self.effective_base())
    }

    /// The comparison the reviewer reads.
    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }

    /// The same branch comparison reading `comparison` instead, as when a
    /// carrier leaves some of its content unloaded.
    #[must_use]
    pub fn with_comparison(mut self, comparison: Comparison) -> Self {
        self.comparison = comparison;
        self
    }
}
