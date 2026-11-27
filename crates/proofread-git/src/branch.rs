//! A branch as one aggregate review: a target and a feature, compared.
//!
//! The adapter pins both sides to commit identities, resolves their merge base,
//! and reads one explicit original/modified comparison for the requested mode.
//! It is a read of the object store only: nothing is checked out, no ref moves,
//! and neither the index nor a working file is consulted, so reviewing a branch
//! cannot disturb work in progress.

use std::path::Path;

use proofread_review::{
    BranchComparison, BranchComparisonMode, Comparison, ComparisonId, PinnedRevision, Snapshot,
    SnapshotId,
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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BranchRequest {
    base: PinnedRevision,
    head: PinnedRevision,
    mode: BranchComparisonMode,
}

impl BranchRequest {
    /// Asks for `head` compared with `base` in `mode`.
    pub fn new(base: PinnedRevision, head: PinnedRevision, mode: BranchComparisonMode) -> Self {
        Self { base, head, mode }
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
    BranchComparison::new(
        request.base().clone(),
        request.head().clone(),
        merge_base.map(|oid| oid.to_string()),
        request.mode(),
        comparison,
    )
    .ok_or_else(|| Problem::new("The merge base disappeared while it was being read."))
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
