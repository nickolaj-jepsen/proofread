use std::path::{Path, PathBuf};

use crate::RepositoryId;
use crate::history::read_ref_tips;
use crate::open::{head_state, open_repository};
use crate::problem::Problem;
use crate::{HeadState, RefKind, RefTip};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeEntry {
    #[serde(with = "crate::wire_path")]
    path: PathBuf,
    name: String,
    head: Option<HeadState>,
    problem: Option<String>,
    is_main: bool,
}

impl WorktreeEntry {
    pub(crate) fn new(
        path: PathBuf,
        name: String,
        head: Option<HeadState>,
        problem: Option<String>,
        is_main: bool,
    ) -> Self {
        Self {
            path,
            name,
            head,
            problem,
            is_main,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn head(&self) -> Option<&HeadState> {
        self.head.as_ref()
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn is_main(&self) -> bool {
        self.is_main
    }
}

pub const BRANCH_ACTIVITY_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BranchActivity {
    tip: RefTip,
    committed_seconds: i64,
    ahead: Option<usize>,
}

impl BranchActivity {
    pub fn tip(&self) -> &RefTip {
        &self.tip
    }

    pub fn committed_seconds(&self) -> i64 {
        self.committed_seconds
    }

    pub fn ahead(&self) -> Option<usize> {
        self.ahead
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NavigationCatalog {
    worktrees: Vec<WorktreeEntry>,
    refs: Vec<RefTip>,
    tags: Vec<RefTip>,
    #[serde(default)]
    remotes: Vec<String>,
    default_branch: Option<String>,
    branch_activity: Vec<BranchActivity>,
    problem: Option<String>,
}

impl NavigationCatalog {
    pub fn worktrees(&self) -> &[WorktreeEntry] {
        &self.worktrees
    }

    pub fn refs(&self) -> &[RefTip] {
        &self.refs
    }

    pub fn tags(&self) -> &[RefTip] {
        &self.tags
    }

    pub fn remotes(&self) -> &[String] {
        &self.remotes
    }

    pub fn default_branch(&self) -> Option<&str> {
        self.default_branch.as_deref()
    }

    pub fn branch_activity(&self) -> &[BranchActivity] {
        &self.branch_activity
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }
}

pub fn read_navigation(path: impl AsRef<Path>) -> Result<NavigationCatalog, Problem> {
    let repository = open_repository(path.as_ref())?;
    let expected = repository_id(&repository);

    let mut worktrees: Vec<WorktreeEntry> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut problem: Option<String> = None;

    match main_checkout(&repository, &expected) {
        MainCheckout::Found(main_path) => {
            seen.push(canonical(&main_path));
            worktrees.push(describe_checkout(main_path, true, &expected));
        }
        MainCheckout::Unknown => {
            problem = Some(
                "This repository's main checkout cannot be identified from its Git \
                 directory, so only existing worktrees are listed."
                    .to_owned(),
            );
        }
        MainCheckout::NotACheckout => {}
    }

    let names = repository
        .worktrees()
        .map_err(|error| Problem::new(format!("The worktrees could not be listed: {error}")))?;
    let mut linked: Vec<WorktreeEntry> = Vec::new();
    for index in 0..names.len() {
        let Ok(Some(name)) = names.get(index) else {
            continue;
        };
        match repository.find_worktree(name) {
            Ok(worktree) => {
                let path = native(worktree.path());
                let key = canonical(&path);
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                linked.push(describe_checkout(path, false, &expected));
            }
            Err(error) => {
                problem.get_or_insert_with(|| {
                    format!("A linked worktree `{name}` could not be read: {error}")
                });
            }
        }
    }
    linked.sort_by(|left, right| left.name.cmp(&right.name));
    worktrees.extend(linked);

    let all_tips = read_ref_tips(&repository)?;
    let tags: Vec<RefTip> = all_tips
        .iter()
        .filter(|tip| tip.kind() == RefKind::Tag)
        .cloned()
        .collect();
    let refs: Vec<RefTip> = all_tips
        .into_iter()
        .filter(|tip| !matches!(tip.kind(), RefKind::Head | RefKind::Tag))
        .collect();
    let remotes = repository
        .remotes()
        .map(|names| {
            let mut remotes: Vec<String> = names
                .iter()
                .flatten()
                .flatten()
                .map(str::to_owned)
                .collect();
            remotes.sort();
            remotes.dedup();
            remotes
        })
        .unwrap_or_default();
    let default_branch = default_branch(&repository, &refs);
    let branch_activity = branch_activity(&repository, &refs, default_branch.as_deref());
    Ok(NavigationCatalog {
        worktrees,
        refs,
        tags,
        remotes,
        default_branch,
        branch_activity,
        problem,
    })
}

fn branch_activity(
    repository: &git2::Repository,
    refs: &[RefTip],
    default: Option<&str>,
) -> Vec<BranchActivity> {
    let default_oid = default
        .and_then(|name| refs.iter().find(|tip| tip.name() == name))
        .and_then(|tip| git2::Oid::from_str(tip.oid()).ok());
    let mut activity: Vec<BranchActivity> = refs
        .iter()
        .filter(|tip| tip.kind() == RefKind::LocalBranch && Some(tip.name()) != default)
        .filter_map(|tip| {
            let oid = git2::Oid::from_str(tip.oid()).ok()?;
            let commit = repository.find_commit(oid).ok()?;
            Some(BranchActivity {
                tip: tip.clone(),
                committed_seconds: commit.time().seconds(),
                ahead: None,
            })
        })
        .collect();
    activity.sort_by(|left, right| {
        right
            .committed_seconds
            .cmp(&left.committed_seconds)
            .then_with(|| left.tip.name().cmp(right.tip.name()))
    });
    activity.truncate(BRANCH_ACTIVITY_LIMIT);
    if let Some(default_oid) = default_oid {
        for entry in &mut activity {
            let Ok(oid) = git2::Oid::from_str(entry.tip.oid()) else {
                continue;
            };
            // Unrelated histories have no "ahead" worth saying.
            if repository.merge_base(oid, default_oid).is_err() {
                continue;
            }
            entry.ahead = repository
                .graph_ahead_behind(oid, default_oid)
                .ok()
                .map(|(ahead, _)| ahead);
        }
    }
    activity
}

fn default_branch(repository: &git2::Repository, refs: &[RefTip]) -> Option<String> {
    let listed = |name: &str| refs.iter().any(|tip| tip.name() == name);
    let mut remote_heads: Vec<(String, String)> = Vec::new();
    if let Ok(references) = repository.references_glob("refs/remotes/*/HEAD") {
        for reference in references.flatten() {
            if let (Ok(name), Ok(Some(target))) = (reference.name(), reference.symbolic_target()) {
                remote_heads.push((name.to_owned(), target.to_owned()));
            }
        }
    }
    remote_heads.sort_by_key(|(name, _)| !name.starts_with("refs/remotes/origin/"));
    for (_, target) in &remote_heads {
        let local = target
            .strip_prefix("refs/remotes/")
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, branch)| format!("refs/heads/{branch}"));
        if let Some(local) = local.filter(|local| listed(local)) {
            return Some(local);
        }
        if listed(target) {
            return Some(target.clone());
        }
    }
    ["refs/heads/main", "refs/heads/master"]
        .into_iter()
        .find(|name| listed(name))
        .map(str::to_owned)
}

pub(crate) enum MainCheckout {
    Found(PathBuf),
    Unknown,
    NotACheckout,
}

/// A linked worktree's shared Git directory has no general back-pointer to the
/// main working tree: the conventional layout puts it in the parent directory,
/// but a repository created with `--separate-git-dir` stores its Git directory
/// wherever the user asked, so that parent may be an unrelated repository.
pub(crate) fn main_checkout(
    repository: &git2::Repository,
    expected: &RepositoryId,
) -> MainCheckout {
    if !repository.is_worktree() {
        return match repository.workdir() {
            Some(workdir) => MainCheckout::Found(workdir.to_path_buf()),
            None => MainCheckout::NotACheckout,
        };
    }
    if let Some(hinted) = configured_worktree(repository)
        && let Some(found) = opens_as(hinted, expected)
    {
        return MainCheckout::Found(found);
    }
    match repository.commondir().parent() {
        Some(parent) => match opens_as(parent.to_path_buf(), expected) {
            Some(found) => MainCheckout::Found(found),
            None => MainCheckout::Unknown,
        },
        None => MainCheckout::Unknown,
    }
}

fn configured_worktree(repository: &git2::Repository) -> Option<PathBuf> {
    let configured = repository.config().ok()?.get_path("core.worktree").ok()?;
    Some(if configured.is_absolute() {
        configured
    } else {
        repository.commondir().join(configured)
    })
}

fn opens_as(path: PathBuf, expected: &RepositoryId) -> Option<PathBuf> {
    let repository = open_repository(&path).ok()?;
    (repository_id(&repository) == *expected).then_some(path)
}

pub(crate) fn repository_id(repository: &git2::Repository) -> RepositoryId {
    RepositoryId::new(
        repository
            .commondir()
            .canonicalize()
            .unwrap_or_else(|_| repository.commondir().to_path_buf())
            .display()
            .to_string(),
    )
}

fn describe_checkout(path: PathBuf, is_main: bool, expected: &RepositoryId) -> WorktreeEntry {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let repository = match open_repository(&path) {
        Ok(repository) => repository,
        Err(error) => {
            return WorktreeEntry::new(
                path,
                name,
                None,
                Some(format!(
                    "This checkout could not be opened: {}",
                    error.message()
                )),
                is_main,
            );
        }
    };
    if repository_id(&repository) != *expected {
        return WorktreeEntry::new(
            path,
            name,
            None,
            Some(
                "This checkout now belongs to a different repository, so it cannot be \
                 opened as part of this one."
                    .to_owned(),
            ),
            is_main,
        );
    }
    match head_state(&repository) {
        Ok(head) => WorktreeEntry::new(path, name, Some(head), None, is_main),
        Err(error) => {
            WorktreeEntry::new(path, name, None, Some(error.message().to_owned()), is_main)
        }
    }
}

/// A path as this system writes it: Git writes a linked checkout's as
/// `C:/work/review` on Windows as well, beside a main one's `C:\work`.
fn native(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.components().collect()
    } else {
        path.to_path_buf()
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
