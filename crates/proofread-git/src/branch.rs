use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use std::hash::{Hash, Hasher};

use proofread_comparison::{
    BranchCommit, BranchComparison, BranchComparisonMode, Comparison, ComparisonId, PinnedRevision,
    ReviewShape, Snapshot, SnapshotId,
};

use crate::commit::{changed_files, diff_against};
use crate::open::{open_repository, short};
use crate::problem::Problem;
use crate::snapshot::is_uncommitted_name;
use crate::time::format_timestamp;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BranchRequest {
    base: PinnedRevision,
    head: PinnedRevision,
    mode: BranchComparisonMode,
    // A request saved or sent by an older build carries neither: both name the
    // review, and a review without them is one of two named branches.
    #[serde(default)]
    on: Option<String>,
    #[serde(default)]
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
    pub fn new(base: PinnedRevision, head: PinnedRevision, mode: BranchComparisonMode) -> Self {
        Self {
            base,
            head,
            mode,
            on: None,
            shape: None,
        }
    }

    #[must_use]
    pub fn with_on(mut self, on: Option<String>) -> Self {
        self.on = on;
        self
    }

    pub fn on(&self) -> Option<&str> {
        self.on.as_deref()
    }

    #[must_use]
    pub fn with_shape(mut self, shape: Option<ReviewShape>) -> Self {
        self.shape = shape.map(Box::new);
        self
    }

    pub fn shape(&self) -> Option<&ReviewShape> {
        self.shape.as_deref()
    }

    pub fn base(&self) -> &PinnedRevision {
        &self.base
    }

    pub fn head(&self) -> &PinnedRevision {
        &self.head
    }

    pub fn mode(&self) -> BranchComparisonMode {
        self.mode
    }

    pub fn in_mode(&self, mode: BranchComparisonMode) -> Self {
        Self {
            base: self.base.clone(),
            head: self.head.clone(),
            mode,
            on: self.on.clone(),
            shape: self.shape.clone(),
        }
    }

    pub fn comparison_id(&self) -> ComparisonId {
        ComparisonId::new(format!(
            "git/branch/{}/{}/{}",
            self.mode.token(),
            self.base.id(),
            self.head.id()
        ))
    }
}

pub fn pin_revision(path: impl AsRef<Path>, revision: &str) -> Result<PinnedRevision, Problem> {
    let repository = open_repository(path.as_ref())?;
    let commit = repository
        .revparse_single(revision)
        .and_then(|object| object.peel_to_commit())
        .map_err(|error| Problem::new(format!("`{revision}` does not name a commit: {error}")))?;
    Ok(PinnedRevision::new(revision, commit.id().to_string()))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitHolding {
    first_parent: Option<String>,
    on_default: bool,
    holders: Vec<BranchHolding>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchHolding {
    name: String,
    merge_base: Option<String>,
    to_tip: Option<usize>,
    up_to_here: Option<usize>,
    whole: Option<usize>,
}

impl CommitHolding {
    pub fn first_parent(&self) -> Option<&str> {
        self.first_parent.as_deref()
    }

    pub fn on_default(&self) -> bool {
        self.on_default
    }

    pub fn holders(&self) -> &[BranchHolding] {
        &self.holders
    }

    #[must_use]
    pub fn with_counts_at_most(mut self, most: usize) -> Self {
        for holder in &mut self.holders {
            holder.to_tip = holder.to_tip.map(|count| count.min(most));
            holder.up_to_here = holder.up_to_here.map(|count| count.min(most));
            holder.whole = holder.whole.map(|count| count.min(most));
        }
        self
    }

    #[must_use]
    pub fn holders_among(self, asked: &[crate::RefTip]) -> Self {
        let mut held: std::collections::HashMap<&str, &BranchHolding> =
            std::collections::HashMap::new();
        for holder in &self.holders {
            held.entry(holder.name.as_str()).or_insert(holder);
        }
        let mut holders: Vec<BranchHolding> = Vec::with_capacity(asked.len());
        for tip in asked {
            // Removing the entry answers a name asked twice only once.
            if let Some(holder) = held.remove(tip.name()) {
                holders.push(holder.clone());
            }
        }
        Self { holders, ..self }
    }

    #[must_use]
    pub fn with_holders_from(mut self, other: Self) -> Self {
        self.holders.extend(other.holders);
        self
    }
}

impl BranchHolding {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn merge_base(&self) -> Option<&str> {
        self.merge_base.as_deref()
    }

    pub fn to_tip(&self) -> Option<usize> {
        self.to_tip
    }

    pub fn up_to_here(&self) -> Option<usize> {
        self.up_to_here
    }

    pub fn whole(&self) -> Option<usize> {
        self.whole
    }
}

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

pub fn read_commit_holding(
    path: impl AsRef<Path>,
    commit: &str,
    branches: &[crate::RefTip],
    default: Option<&crate::RefTip>,
) -> Result<CommitHolding, Problem> {
    let repository = open_repository(path.as_ref())?;
    let id = git2::Oid::from_str(commit)
        .map_err(|error| Problem::new(format!("`{commit}` is not a commit id: {error}")))?;
    let commit = repository
        .find_commit(id)
        .map_err(|error| Problem::new(format!("`{commit}` is not a commit here: {error}")))?;
    let parent = commit.parent_ids().next();
    let tips = branches
        .iter()
        .chain(default)
        .filter_map(|tip| git2::Oid::from_str(tip.oid()).ok());
    // One unreadable branch fails the shared walk, and must not hide the rest.
    let descendants = descendants_of(path.as_ref(), id, tips);
    let holds = |tip: &str| {
        git2::Oid::from_str(tip).is_ok_and(|tip| {
            tip == id
                || descendants.as_ref().map_or_else(
                    || repository.graph_descendant_of(tip, id).unwrap_or(false),
                    |found| found.contains(&tip),
                )
        })
    };
    let default_oid = default.and_then(|tip| git2::Oid::from_str(tip.oid()).ok());
    // Branches often share a tip or the place they left the default branch.
    let merge_bases: RefCell<HashMap<git2::Oid, Option<git2::Oid>>> = RefCell::default();
    let merge_base_of = |default: git2::Oid, tip: git2::Oid| {
        *merge_bases
            .borrow_mut()
            .entry(tip)
            .or_insert_with(|| repository.merge_base(default, tip).ok())
    };
    let counts: RefCell<HashMap<(git2::Oid, git2::Oid), Option<usize>>> = RefCell::default();
    let count = |base: Option<git2::Oid>, head: Option<git2::Oid>| {
        let (base, head) = (base?, head?);
        *counts
            .borrow_mut()
            .entry((base, head))
            .or_insert_with(|| commits_only_in(&repository, head, base))
    };
    let holders = branches
        .iter()
        .filter(|branch| holds(branch.oid()))
        .map(|branch| {
            let tip = git2::Oid::from_str(branch.oid()).ok();
            let merge_base = default
                .filter(|default| default.name() != branch.name())
                .and(default_oid)
                .zip(tip)
                .and_then(|(default, tip)| merge_base_of(default, tip));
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
        first_parent: parent.map(|parent| parent.to_string()),
        on_default: default.is_some_and(|default| holds(default.oid())),
        holders,
    })
}

/// The commits that descend from `commit` among those the tips reach, in one
/// walk: asking for each tip on its own walks the history once per branch.
/// It opens the repository for itself, because a commit looked up leaves a
/// parsed object in libgit2's cache, where the counting walks need the raw one
/// and would read the pack again each time.
fn descendants_of(
    path: &Path,
    commit: git2::Oid,
    tips: impl Iterator<Item = git2::Oid>,
) -> Option<HashSet<git2::Oid>> {
    let repository = open_repository(path).ok()?;
    let mut walk = repository.revwalk().ok()?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)
        .ok()?;
    for tip in tips {
        walk.push(tip).ok()?;
    }
    for parent in repository.find_commit(commit).ok()?.parent_ids() {
        walk.hide(parent).ok()?;
    }
    let mut found = HashSet::from([commit]);
    for oid in walk {
        let oid = oid.ok()?;
        let commit = repository.find_commit(oid).ok()?;
        if commit.parent_ids().any(|parent| found.contains(&parent)) {
            found.insert(oid);
        }
    }
    Some(found)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TipMove {
    Same,
    Moved {
        to: String,
        new_commits: Option<usize>,
    },
    Gone,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchTips {
    base: TipMove,
    head: TipMove,
}

impl BranchTips {
    pub(crate) fn new(base: TipMove, head: TipMove) -> Self {
        Self { base, head }
    }

    pub fn base(&self) -> &TipMove {
        &self.base
    }

    pub fn head(&self) -> &TipMove {
        &self.head
    }

    pub fn moved(&self) -> bool {
        self.base != TipMove::Same || self.head != TipMove::Same
    }
}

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

pub(crate) fn new_commits_since(
    repository: &git2::Repository,
    was: git2::Oid,
    now: git2::Oid,
) -> Option<usize> {
    if !repository.graph_descendant_of(now, was).unwrap_or(false) {
        return None;
    }
    commits_only_in(repository, now, was)
}

fn commits_only_in(repository: &git2::Repository, now: git2::Oid, was: git2::Oid) -> Option<usize> {
    let mut walk = repository.revwalk().ok()?;
    walk.push(now).ok()?;
    walk.hide(was).ok()?;
    Some(walk.count())
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NewSince {
    count: usize,
    rewritten: bool,
}

impl NewSince {
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }

    #[must_use]
    pub fn rewritten(&self) -> bool {
        self.rewritten
    }

    #[must_use]
    pub fn with_count_at_most(mut self, most: usize) -> Self {
        self.count = self.count.min(most);
        self
    }
}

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

pub fn read_branch_comparison(
    path: impl AsRef<Path>,
    request: &BranchRequest,
) -> Result<BranchComparison, Problem> {
    let repository = open_repository(path.as_ref())?;
    crate::copies::hold_read(&repository, request.base().id(), request.head().id());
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
            if is_uncommitted_name(request.head().name()) {
                "Uncommitted changes".to_owned()
            } else if request.head().name() == request.head().id() {
                request.head().short_id().to_owned()
            } else {
                format!("{} · {}", request.head().name(), request.head().short_id())
            },
        ),
        files,
    );
    // A snapshot is not a commit the reviewer has: it is not listed as one.
    let (commits, truncated) = if is_uncommitted_name(request.head().name()) {
        (Vec::new(), false)
    } else {
        feature_commits(&repository, &head_commit, &base_commit_id)?
    };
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

const MAX_FEATURE_COMMITS: usize = 200;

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
        let when = commit.author().when();
        commits.push(
            BranchCommit::new(
                oid.to_string(),
                commit.summary().ok().flatten().unwrap_or("(no subject)"),
                commit.author().name().unwrap_or("unknown author"),
                when.seconds(),
            )
            .with_authored_at(format_timestamp(when.seconds(), when.offset_minutes()))
            .with_parents(commit.parent_ids().map(|id| id.to_string()).collect()),
        );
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

    fn tip(name: &str) -> crate::RefTip {
        tip_at(name, &"a".repeat(40))
    }

    fn tip_at(name: &str, oid: &str) -> crate::RefTip {
        serde_json::from_value(serde_json::json!({
            "name": name, "kind": "LocalBranch", "oid": oid,
        }))
        .expect("a branch tip")
    }

    /// Each branch asked on its own: what [`read_commit_holding`] must answer.
    fn plain_commit_holding(
        path: &Path,
        commit: &str,
        branches: &[crate::RefTip],
        default: Option<&crate::RefTip>,
    ) -> Result<CommitHolding, Problem> {
        let repository = open_repository(path)?;
        let id = git2::Oid::from_str(commit)
            .map_err(|error| Problem::new(format!("`{commit}` is not a commit id: {error}")))?;
        let first_parent = repository
            .find_commit(id)
            .map_err(|error| Problem::new(format!("`{commit}` is not a commit here: {error}")))?
            .parent_ids()
            .next()
            .map(|parent| parent.to_string());
        let holds = |tip: &str| {
            git2::Oid::from_str(tip).is_ok_and(|tip| {
                tip == id || repository.graph_descendant_of(tip, id).unwrap_or(false)
            })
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

    #[test]
    fn a_holding_read_in_one_walk_matches_asking_each_branch_on_its_own() {
        // Xorshift: the same graphs on every run.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % bound as u64).unwrap()
        };
        let (mut holders, mut compared) = (0, 0);
        for round in 0..60 {
            let dir = tempfile::TempDir::new().unwrap();
            let repository = git2::Repository::init_bare(dir.path()).unwrap();
            let tree = repository.treebuilder(None).unwrap().write().unwrap();
            let tree = repository.find_tree(tree).unwrap();
            // Every third graph has clocks that disagree with the order.
            let skew = if round % 3 == 0 { 400 } else { 1 };
            let mut commits: Vec<git2::Oid> = Vec::new();
            for number in 0..2 + below(30) {
                let mut parents: Vec<git2::Oid> = Vec::new();
                // One in fifteen starts a history of its own.
                if !commits.is_empty() && below(15) != 0 {
                    for _ in 0..1 + below(3) {
                        let recent = 1 + below(commits.len().min(8));
                        let parent = commits[commits.len() - recent];
                        if !parents.contains(&parent) {
                            parents.push(parent);
                        }
                    }
                }
                let parents: Vec<git2::Commit<'_>> = parents
                    .iter()
                    .map(|oid| repository.find_commit(*oid).unwrap())
                    .collect();
                let seconds = 1_700_000_000 + i64::try_from(number * 10 + below(skew)).unwrap();
                let time = git2::Time::new(seconds, 0);
                let author = git2::Signature::new("Ada", "ada@example.com", &time).unwrap();
                let message = format!("{round} {number}");
                let parents: Vec<_> = parents.iter().collect();
                commits.push(
                    repository
                        .commit(None, &author, &author, &message, &tree, &parents)
                        .unwrap(),
                );
            }
            let mut branches: Vec<crate::RefTip> = (0..1 + below(8))
                .map(|ix| {
                    tip_at(
                        &format!("b{ix}"),
                        &commits[below(commits.len())].to_string(),
                    )
                })
                .collect();
            // A tip that is not here, or is no id at all, holds nothing.
            if round % 5 == 0 {
                branches.insert(below(branches.len()), tip_at("gone", &"a".repeat(40)));
            }
            if round % 7 == 0 {
                branches.push(tip_at("broken", "not an id"));
            }
            let elsewhere = tip_at("elsewhere", &commits[below(commits.len())].to_string());
            let one_of_them = branches[below(branches.len())].clone();
            for commit in &commits {
                for default in [None, Some(&elsewhere), Some(&one_of_them)] {
                    let commit = commit.to_string();
                    let found =
                        read_commit_holding(dir.path(), &commit, &branches, default).unwrap();
                    let plain =
                        plain_commit_holding(dir.path(), &commit, &branches, default).unwrap();
                    assert_eq!(found, plain, "round {round}, commit {commit}");
                    holders += found.holders().len();
                    compared += branches.len();
                }
            }
        }
        assert!(0 < holders && holders < compared, "both answers occur");
    }

    fn holding() -> CommitHolding {
        serde_json::from_value(serde_json::json!({
            "first_parent": "b".repeat(40),
            "on_default": false,
            "holders": [
                {"name": "refs/heads/main", "merge_base": null,
                 "to_tip": 999_999_999, "up_to_here": 3, "whole": null},
                {"name": "refs/heads/topic", "merge_base": null,
                 "to_tip": null, "up_to_here": null, "whole": 999_999_999},
            ],
        }))
        .expect("a holding")
    }

    #[test]
    fn a_holding_is_cut_to_the_branches_that_were_asked_about() {
        let tips = [tip("refs/heads/topic"), tip("refs/heads/other")];
        let cut = holding().holders_among(&tips).with_counts_at_most(10);
        assert_eq!(
            cut.holders()
                .iter()
                .map(BranchHolding::name)
                .collect::<Vec<_>>(),
            ["refs/heads/topic"],
            "a branch nobody asked about is dropped"
        );
        assert_eq!(cut.holders()[0].whole(), Some(10), "its count is bounded");
        assert_eq!(cut.first_parent(), Some("b".repeat(40).as_str()));
        assert!(!cut.on_default());

        let repeated = holding()
            .with_holders_from(holding())
            .holders_among(&[tip("refs/heads/main"), tip("refs/heads/main")]);
        assert_eq!(
            repeated.holders().len(),
            1,
            "a branch asked twice is reported once"
        );
        assert_eq!(repeated.holders()[0].name(), "refs/heads/main");
        assert_eq!(repeated.holders()[0].to_tip(), Some(999_999_999));

        let tips = [tip("refs/heads/topic"), tip("refs/heads/main")];
        let ordered = holding().with_holders_from(holding()).holders_among(&tips);
        assert_eq!(
            ordered
                .holders()
                .iter()
                .map(BranchHolding::name)
                .collect::<Vec<_>>(),
            ["refs/heads/topic", "refs/heads/main"],
            "the order asked is the order answered"
        );
        assert!(
            holding().holders_among(&[]).holders().is_empty(),
            "nothing asked about means no holder"
        );
    }

    #[test]
    fn a_new_since_count_is_bounded() {
        let newer: NewSince = serde_json::from_value(serde_json::json!({
            "count": usize::MAX, "rewritten": false,
        }))
        .expect("a count");
        assert_eq!(newer.clone().with_count_at_most(10).count(), 10);
        assert_eq!(newer.with_count_at_most(usize::MAX).count(), usize::MAX);
    }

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
