//! A branch as one aggregate review: a target and a feature, compared.
//!
//! The adapter pins both sides to commit identities, resolves their merge base,
//! and reads one explicit original/modified comparison for the requested mode.
//! It is a read of the object store only: nothing is checked out, no ref moves,
//! and neither the index nor a working file is consulted, so reviewing a branch
//! cannot disturb work in progress.

use std::path::Path;

use std::hash::{Hash, Hasher};

use proofread_comparison::{
    BranchCommit, BranchComparison, BranchComparisonMode, Comparison, ComparisonId, PinnedRevision,
    ReviewShape, Snapshot, SnapshotId,
};

use crate::commit::{changed_files, diff_against};
use crate::open::{open_repository, short};
use crate::problem::Problem;

/// One branch comparison the workspace asks for: both sides, already pinned,
/// and the mode that turns them into a baseline.
///
/// Because the sides are commit identities, a read is repeatable: asking again
/// after a branch moved compares what the reviewer chose, not where the names
/// point now.
///
/// Two requests are equal when they are the same review: the same base, head
/// and mode. The branch it was chosen `on` and the [shape](ReviewShape) it was
/// started as are attributes that name it, not part of what is read, so the
/// same review chosen from another branch is still the one review.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BranchRequest {
    base: PinnedRevision,
    head: PinnedRevision,
    mode: BranchComparisonMode,
    on: Option<String>,
    shape: Option<Box<ReviewShape>>,
}

impl PartialEq for BranchRequest {
    fn eq(&self, other: &Self) -> bool {
        (&self.base, &self.head, self.mode) == (&other.base, &other.head, other.mode)
    }
}

impl Eq for BranchRequest {}

impl Hash for BranchRequest {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.base, &self.head, self.mode).hash(state);
    }
}

impl BranchRequest {
    /// Asks for `head` compared with `base` in `mode`.
    pub fn new(base: PinnedRevision, head: PinnedRevision, mode: BranchComparisonMode) -> Self {
        Self {
            base,
            head,
            mode,
            on: None,
            shape: None,
        }
    }

    /// The same request for a commit or range chosen on the branch `on`, which
    /// names the review. It is not part of what is read.
    #[must_use]
    pub fn with_on(mut self, on: Option<String>) -> Self {
        self.on = on;
        self
    }

    /// The branch the commit or range was chosen on, when there was one.
    pub fn on(&self) -> Option<&str> {
        self.on.as_deref()
    }

    /// The same request started as `shape`, which decides how the review is
    /// named. A request with no shape is a review of two named branches.
    #[must_use]
    pub fn with_shape(mut self, shape: Option<ReviewShape>) -> Self {
        self.shape = shape.map(Box::new);
        self
    }

    /// How the review was started, when it was not as two named branches.
    pub fn shape(&self) -> Option<&ReviewShape> {
        self.shape.as_deref()
    }

    /// The target revision.
    pub fn base(&self) -> &PinnedRevision {
        &self.base
    }

    /// The feature revision.
    pub fn head(&self) -> &PinnedRevision {
        &self.head
    }

    /// The mode that decides the comparison's baseline.
    pub fn mode(&self) -> BranchComparisonMode {
        self.mode
    }

    /// The same two pinned revisions in another mode.
    pub fn in_mode(&self, mode: BranchComparisonMode) -> Self {
        Self {
            base: self.base.clone(),
            head: self.head.clone(),
            mode,
            on: self.on.clone(),
            shape: self.shape.clone(),
        }
    }

    /// The identity of the comparison this request reads.
    ///
    /// It follows the pinned revisions and the mode, never the read, so it is
    /// known before the comparison is prepared.
    pub fn comparison_id(&self) -> ComparisonId {
        ComparisonId::new(format!(
            "git/branch/{}/{}/{}",
            self.mode.token(),
            self.base.id(),
            self.head.id()
        ))
    }
}

/// Resolve a branch name or revision to the commit it names now.
///
/// This is the one moment a name is allowed to mean anything: the result is
/// pinned, and every later read uses the commit identity.
pub fn pin_revision(path: impl AsRef<Path>, revision: &str) -> Result<PinnedRevision, Problem> {
    let repository = open_repository(path.as_ref())?;
    let commit = repository
        .revparse_single(revision)
        .and_then(|object| object.peel_to_commit())
        .map_err(|error| Problem::new(format!("`{revision}` does not name a commit: {error}")))?;
    Ok(PinnedRevision::new(revision, commit.id().to_string()))
}

/// Whether `commit` is `tip` or reachable from it: whether the branch at `tip`
/// holds the commit. A name or id that does not resolve holds nothing.
pub fn is_reachable_from(path: impl AsRef<Path>, commit: &str, tip: &str) -> bool {
    let Ok(repository) = open_repository(path.as_ref()) else {
        return false;
    };
    let (Ok(commit), Ok(tip)) = (git2::Oid::from_str(commit), git2::Oid::from_str(tip)) else {
        return false;
    };
    commit == tip || repository.graph_descendant_of(tip, commit).unwrap_or(false)
}

/// What became of one pinned side of a branch review since it was pinned.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TipMove {
    /// The name still resolves to the pinned commit.
    Same,
    /// The name now resolves to another commit.
    Moved {
        /// The full id it resolves to now.
        to: String,
        /// How many commits the new tip has that the pinned one did not, when
        /// the pinned tip is an ancestor of the new one. `None` means history
        /// was rewritten: the pinned tip is not behind the new one.
        new_commits: Option<usize>,
    },
    /// The name no longer resolves to a commit.
    Gone,
}

/// What became of both sides of a branch review.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchTips {
    base: TipMove,
    head: TipMove,
}

impl BranchTips {
    /// What became of the target.
    pub fn base(&self) -> &TipMove {
        &self.base
    }

    /// What became of the feature.
    pub fn head(&self) -> &TipMove {
        &self.head
    }

    /// Whether either side is not what was pinned.
    pub fn moved(&self) -> bool {
        self.base != TipMove::Same || self.head != TipMove::Same
    }
}

/// Look up where the names a review was pinned from point now.
///
/// It reads references and the commit graph only: no ref, index or working
/// file is written, and nothing is fetched. A name that no longer resolves is
/// reported as [`TipMove::Gone`], not as an error; an error means the
/// repository itself could not be read, so nothing is known.
pub fn check_branch_tips(
    path: impl AsRef<Path>,
    base: &PinnedRevision,
    head: &PinnedRevision,
) -> Result<BranchTips, Problem> {
    let repository = open_repository(path.as_ref())?;
    Ok(BranchTips {
        base: tip_move(&repository, base),
        head: tip_move(&repository, head),
    })
}

fn tip_move(repository: &git2::Repository, pinned: &PinnedRevision) -> TipMove {
    let Some(now) = repository
        .revparse_single(pinned.name())
        .ok()
        .and_then(|object| object.peel_to_commit().ok())
    else {
        return TipMove::Gone;
    };
    let now = now.id();
    let Ok(was) = git2::Oid::from_str(pinned.id()) else {
        return TipMove::Gone;
    };
    if now == was {
        return TipMove::Same;
    }
    TipMove::Moved {
        to: now.to_string(),
        new_commits: new_commits_since(repository, was, now),
    }
}

/// How many commits `now` has that `was` does not, when `was` is behind `now`.
fn new_commits_since(
    repository: &git2::Repository,
    was: git2::Oid,
    now: git2::Oid,
) -> Option<usize> {
    if !repository.graph_descendant_of(now, was).unwrap_or(false) {
        return None;
    }
    let mut walk = repository.revwalk().ok()?;
    walk.push(now).ok()?;
    walk.hide(was).ok()?;
    Some(walk.count())
}

/// Read one branch comparison.
///
/// [`BranchComparisonMode::MergeBase`] compares the feature tip with the merge
/// base of both tips; histories that share no commit are refused with the
/// reason, because there is no baseline to start from. [`BranchComparisonMode::TipToTip`]
/// compares the two trees directly and needs no ancestor. When the sides have
/// several equally good merge bases, libgit2's choice is used.
pub fn read_branch_comparison(
    path: impl AsRef<Path>,
    request: &BranchRequest,
) -> Result<BranchComparison, Problem> {
    let repository = open_repository(path.as_ref())?;
    let base_commit = find_commit(&repository, request.base())?;
    let head_commit = find_commit(&repository, request.head())?;
    let merge_base = match repository.merge_base(base_commit.id(), head_commit.id()) {
        Ok(oid) => Some(oid),
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(error) => {
            return Err(Problem::new(format!(
                "The merge base of `{}` and `{}` could not be found: {error}",
                request.base().name(),
                request.head().name()
            )));
        }
    };
    let base_commit_id = base_commit.id();
    let (original_commit, original_label) = match request.mode() {
        BranchComparisonMode::MergeBase => {
            let oid = merge_base.ok_or_else(|| {
                Problem::new(format!(
                    "`{}` and `{}` have no common ancestor, so there is no merge base to \
                     compare from. Compare tip to tip instead.",
                    request.base().name(),
                    request.head().name()
                ))
            })?;
            let commit = repository.find_commit(oid).map_err(|error| {
                Problem::new(format!("The merge base {oid} could not be read: {error}"))
            })?;
            (commit, format!("merge base · {}", short(&oid.to_string())))
        }
        BranchComparisonMode::TipToTip => (
            base_commit,
            format!("{} · {}", request.base().name(), request.base().short_id()),
        ),
    };
    let original_tree = original_commit.tree().map_err(|error| {
        Problem::new(format!(
            "The tree of {} could not be read: {error}",
            original_commit.id()
        ))
    })?;
    let head_tree = head_commit.tree().map_err(|error| {
        Problem::new(format!(
            "The tree of `{}` could not be read: {error}",
            request.head().name()
        ))
    })?;
    let diff = diff_against(&repository, Some(&original_tree), &head_tree).map_err(|error| {
        Problem::new(format!(
            "`{}` and `{}` could not be compared: {error}",
            request.base().name(),
            request.head().name()
        ))
    })?;
    let files = changed_files(&repository, &diff)?;
    let comparison = Comparison::new(
        request.comparison_id(),
        Snapshot::new(
            SnapshotId::new(format!("git/tree/{}", original_tree.id())),
            original_label,
        ),
        Snapshot::new(
            SnapshotId::new(format!("git/tree/{}", head_tree.id())),
            format!("{} · {}", request.head().name(), request.head().short_id()),
        ),
        files,
    );
    let (commits, truncated) = feature_commits(&repository, &head_commit, &base_commit_id)?;
    BranchComparison::new(
        request.base().clone(),
        request.head().clone(),
        merge_base.map(|oid| oid.to_string()),
        request.mode(),
        comparison,
    )
    .map(|review| review.with_commits(commits, truncated))
    .ok_or_else(|| Problem::new("The merge base disappeared while it was being read."))
}

/// How many of the feature's commits are named; a longer branch is reported as
/// truncated rather than read without bound.
const MAX_FEATURE_COMMITS: usize = 200;

/// What the feature added since the target: every commit reachable from the
/// feature and not from the target, newest first.
///
/// This is the same set in both modes — the comparison's baseline decides what
/// the diff shows, not which commits the feature made.
fn feature_commits(
    repository: &git2::Repository,
    head: &git2::Commit<'_>,
    base: &git2::Oid,
) -> Result<(Vec<BranchCommit>, bool), Problem> {
    let unreadable = |error: git2::Error| {
        Problem::new(format!(
            "The feature's commits could not be listed: {error}"
        ))
    };
    let mut walk = repository.revwalk().map_err(unreadable)?;
    walk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)
        .map_err(unreadable)?;
    walk.push(head.id()).map_err(unreadable)?;
    walk.hide(*base).map_err(unreadable)?;
    let mut commits = Vec::new();
    for oid in walk {
        let oid = oid.map_err(unreadable)?;
        if commits.len() == MAX_FEATURE_COMMITS {
            return Ok((commits, true));
        }
        let commit = repository.find_commit(oid).map_err(unreadable)?;
        commits.push(BranchCommit::new(
            oid.to_string(),
            commit.summary().ok().flatten().unwrap_or("(no subject)"),
            commit.author().name().unwrap_or("unknown author"),
            commit.author().when().seconds(),
        ));
    }
    Ok((commits, false))
}

fn find_commit<'repo>(
    repository: &'repo git2::Repository,
    revision: &PinnedRevision,
) -> Result<git2::Commit<'repo>, Problem> {
    let oid = git2::Oid::from_str(revision.id()).map_err(|error| {
        Problem::new(format!(
            "`{}` is pinned to `{}`, which is not a commit id: {error}",
            revision.name(),
            revision.id()
        ))
    })?;
    repository.find_commit(oid).map_err(|error| {
        Problem::new(format!(
            "`{}` ({}) could not be read: {error}",
            revision.name(),
            revision.short_id()
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use proofread_comparison::{ReviewPreset, ReviewShape};

    use super::*;

    fn request() -> BranchRequest {
        BranchRequest::new(
            PinnedRevision::new("a".repeat(40), "a".repeat(40)),
            PinnedRevision::new("b".repeat(40), "b".repeat(40)),
            BranchComparisonMode::MergeBase,
        )
    }

    /// The identity of a review is its base, head and mode: the branch it was
    /// chosen on and how it was started name it, and choosing it again from
    /// another branch is not a different review.
    #[test]
    fn the_same_review_chosen_on_another_branch_is_the_same_request() {
        let plain = request();
        let on_foo = request().with_on(Some("agent/foo".to_owned()));
        let on_bar = request()
            .with_on(Some("agent/bar".to_owned()))
            .with_shape(Some(ReviewShape::new(ReviewPreset::Commit)));
        assert_eq!(plain, on_foo);
        assert_eq!(on_foo, on_bar);
        assert_eq!(
            HashSet::from([plain.clone(), on_foo, on_bar]).len(),
            1,
            "equal requests hash alike"
        );
        assert_ne!(plain, plain.in_mode(BranchComparisonMode::TipToTip));
        let other_head = BranchRequest::new(
            plain.base().clone(),
            PinnedRevision::new("c".repeat(40), "c".repeat(40)),
            plain.mode(),
        );
        assert_ne!(plain, other_head);
    }

    /// A request carries what names it through a change of mode.
    #[test]
    fn a_request_keeps_its_name_when_its_mode_changes() {
        let named = request()
            .with_on(Some("agent/foo".to_owned()))
            .with_shape(Some(ReviewShape::new(ReviewPreset::Range)));
        let moved = named.in_mode(BranchComparisonMode::TipToTip);
        assert_eq!(moved.on(), Some("agent/foo"));
        assert_eq!(
            moved.shape().map(|shape| shape.preset),
            Some(ReviewPreset::Range)
        );
    }
}
