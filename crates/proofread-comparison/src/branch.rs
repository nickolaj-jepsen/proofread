use crate::{BranchComparisonMode, Comparison, short_revision};

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PinnedRevision {
    name: String,
    id: String,
}

impl PinnedRevision {
    pub fn new(name: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            id: id.into(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn short_id(&self) -> String {
        short_revision(&self.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchCommit {
    id: String,
    subject: String,
    author: String,
    authored_seconds: i64,
    authored_at: String,
    parents: Vec<String>,
}

impl BranchCommit {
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
            authored_at: String::new(),
            parents: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_parents(mut self, parents: Vec<String>) -> Self {
        self.parents = parents;
        self
    }

    #[must_use]
    pub fn with_authored_at(mut self, authored_at: impl Into<String>) -> Self {
        self.authored_at = authored_at.into();
        self
    }

    /// The first is the one the commit was made on.
    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    /// The date in the author's own time zone, as shown.
    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    /// When the commit was authored, in seconds since the Unix epoch.
    pub fn authored_seconds(&self) -> i64 {
        self.authored_seconds
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn short_id(&self) -> String {
        short_revision(&self.id)
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn author(&self) -> &str {
        &self.author
    }
}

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

    pub fn with_commits(mut self, commits: Vec<BranchCommit>, truncated: bool) -> Self {
        self.commits = commits;
        self.commits_truncated = truncated;
        self
    }

    /// The feature's own commits, newest first.
    pub fn commits(&self) -> &[BranchCommit] {
        &self.commits
    }

    pub fn commits_truncated(&self) -> bool {
        self.commits_truncated
    }

    pub fn base(&self) -> &PinnedRevision {
        &self.base
    }

    pub fn head(&self) -> &PinnedRevision {
        &self.head
    }

    pub fn merge_base(&self) -> Option<&str> {
        self.merge_base.as_deref()
    }

    pub fn mode(&self) -> BranchComparisonMode {
        self.mode
    }

    pub fn effective_base(&self) -> &str {
        match self.mode {
            BranchComparisonMode::MergeBase => {
                self.merge_base.as_deref().unwrap_or_else(|| self.base.id())
            }
            BranchComparisonMode::TipToTip => self.base.id(),
        }
    }

    pub fn effective_base_short(&self) -> String {
        short_revision(self.effective_base())
    }

    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }

    #[must_use]
    pub fn with_comparison(mut self, comparison: Comparison) -> Self {
        self.comparison = comparison;
        self
    }
}
