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

/// Which branches hold one commit, and what the menu of reviews started from
/// it needs to know about each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitHolding {
    first_parent: Option<String>,
    on_default: bool,
    holders: Vec<BranchHolding>,
}

/// One branch that holds a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchHolding {
    name: String,
    merge_base: Option<String>,
    to_tip: Option<usize>,
    up_to_here: Option<usize>,
    whole: Option<usize>,
}

impl CommitHolding {
    /// The full id of the commit's first parent, when it has one.
    pub fn first_parent(&self) -> Option<&str> {
        self.first_parent.as_deref()
    }

    /// Whether the default branch holds the commit too.
    pub fn on_default(&self) -> bool {
        self.on_default
    }

    /// The branches that hold the commit, in the order they were given.
    pub fn holders(&self) -> &[BranchHolding] {
        &self.holders
    }
}

impl BranchHolding {
    /// The full reference name of the branch.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The full id of the commit the branch and the default branch forked
    /// from, when they share history and this is not the default branch.
    pub fn merge_base(&self) -> Option<&str> {
        self.merge_base.as_deref()
    }

    /// How many commits the branch has from the commit's first parent to its
    /// tip: what a review "from here to the tip" covers. `None` for a root
    /// commit.
    pub fn to_tip(&self) -> Option<usize> {
        self.to_tip
    }

    /// How many commits lie between the fork from the default branch and the
    /// commit: what a review "up to here" covers.
    pub fn up_to_here(&self) -> Option<usize> {
        self.up_to_here
    }

    /// How many commits the branch has beyond the fork from the default
    /// branch: what a review of the whole branch covers.
    pub fn whole(&self) -> Option<usize> {
        self.whole
    }
}

/// How many commits `tip` reaches that `base` does not: the commits a review
/// of `base` to `tip` covers. Reads the commit graph, so it belongs on a
/// background thread.
pub fn commits_between(path: impl AsRef<Path>, base: &str, tip: &str) -> Result<usize, Problem> {
    let repository = open_repository(path.as_ref())?;
    let parse = |id: &str| {
        git2::Oid::from_str(id)
            .map_err(|error| Problem::new(format!("`{id}` is not a commit id: {error}")))
    };
    let (base, tip) = (parse(base)?, parse(tip)?);
    commits_only_in(&repository, tip, base)
        .ok_or_else(|| Problem::new("the commits between two revisions could not be counted"))
}

/// Find which of `branches` hold `commit`: its tip is the commit or has it in
/// its history. Reads the commit graph, so it belongs on a background thread.
///
/// For each holder other than `default` this also finds where it forked from
/// `default`, which is the base of a review of the branch up to the commit.
pub fn read_commit_holding(
    path: impl AsRef<Path>,
    commit: &str,
    branches: &[crate::RefTip],
    default: Option<&crate::RefTip>,
) -> Result<CommitHolding, Problem> {
    let repository = open_repository(path.as_ref())?;
    let id = git2::Oid::from_str(commit)
        .map_err(|error| Problem::new(format!("`{commit}` is not a commit id: {error}")))?;
    let first_parent = repository
        .find_commit(id)
        .map_err(|error| Problem::new(format!("`{commit}` is not a commit here: {error}")))?
        .parent_ids()
        .next()
        .map(|parent| parent.to_string());
    let holds = |tip: &str| {
        git2::Oid::from_str(tip)
            .is_ok_and(|tip| tip == id || repository.graph_descendant_of(tip, id).unwrap_or(false))
    };
    let default_oid = default.and_then(|tip| git2::Oid::from_str(tip.oid()).ok());
    let parent = repository
        .find_commit(id)
        .ok()
        .and_then(|commit| commit.parent_ids().next());
    let holders = branches
        .iter()
        .filter(|branch| holds(branch.oid()))
        .map(|branch| {
            let tip = git2::Oid::from_str(branch.oid()).ok();
            let merge_base = default
                .filter(|default| default.name() != branch.name())
                .and(default_oid)
                .zip(tip)
                .and_then(|(default, tip)| repository.merge_base(default, tip).ok());
            let count = |base: Option<git2::Oid>, head: Option<git2::Oid>| {
                commits_only_in(&repository, head?, base?)
            };
            BranchHolding {
                name: branch.name().to_owned(),
                to_tip: count(parent, tip),
                up_to_here: count(merge_base, Some(id)),
                whole: count(merge_base, tip),
                merge_base: merge_base.map(|base| base.to_string()),
            }
        })
        .collect();
    Ok(CommitHolding {
        first_parent,
        on_default: default.is_some_and(|default| holds(default.oid())),
        holders,
    })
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
    commits_only_in(repository, now, was)
}

/// How many commits `now` reaches that `was` does not.
fn commits_only_in(repository: &git2::Repository, now: git2::Oid, was: git2::Oid) -> Option<usize> {
    let mut walk = repository.revwalk().ok()?;
    walk.push(now).ok()?;
    walk.hide(was).ok()?;
    Some(walk.count())
}

/// What a branch gained since a commit the reviewer last saw it at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSince {
    count: usize,
    rewritten: bool,
}

impl NewSince {
    /// How many commits the tip has that the old head does not.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }

    /// Whether the old head is no longer part of the branch (rebased, amended
    /// or reset), so the branch cannot be read as "more commits on top".
    #[must_use]
    pub fn rewritten(&self) -> bool {
        self.rewritten
    }
}

/// Compare the head of an earlier review (`was`) with the branch's tip now.
///
/// It reads the commit graph only, and walks it: call it off the interface's
/// thread. An old head that is not an ancestor of the tip, or is gone, reads
/// as rewritten.
pub fn read_new_since(path: impl AsRef<Path>, was: &str, tip: &str) -> Result<NewSince, Problem> {
    let repository = open_repository(path.as_ref())?;
    let parse = |id: &str| {
        git2::Oid::from_str(id)
            .map_err(|error| Problem::new(format!("`{id}` is not a commit id: {error}")))
    };
    let (was, tip) = (parse(was)?, parse(tip)?);
    if was == tip {
        return Ok(NewSince {
            count: 0,
            rewritten: false,
        });
    }
    let rewritten = !repository.graph_descendant_of(tip, was).unwrap_or(false);
    Ok(NewSince {
        count: commits_only_in(&repository, tip, was).unwrap_or(0),
        rewritten,
    })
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
            // A commit review names its head by the whole id: say it once, short.
            if request.head().name() == request.head().id() {
                request.head().short_id().to_owned()
            } else {
                format!("{} · {}", request.head().name(), request.head().short_id())
            },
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
