use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use proofread_comparison::{BranchCommit, ComparisonId};

use crate::HeadState;
use crate::commit_comparison_id;
use crate::open::{head_state, open_repository, short};
use crate::problem::Problem;
use crate::time::format_timestamp;

pub const HISTORY_PAGE_SIZE: usize = 50;

/// A reader who drags the history's scrollbar far down asks for every commit
/// above the rows in view in one read, so the bound is generous: one walk of
/// that many commits, rather than one walk per page.
const MAX_PAGE: usize = 20_000;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteTracking,
    Tag,
}

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct CommitRef {
    name: String,
    kind: RefKind,
}

impl CommitRef {
    fn new(name: impl Into<String>, kind: RefKind) -> Self {
        Self {
            name: name.into(),
            kind,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> RefKind {
        self.kind
    }

    pub fn display(&self) -> String {
        display_name(&self.name, self.kind)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RefTip {
    name: String,
    kind: RefKind,
    oid: String,
}

impl RefTip {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> RefKind {
        self.kind
    }

    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn short_oid(&self) -> String {
        self.oid.chars().take(7).collect()
    }

    pub fn commit_ref(&self) -> CommitRef {
        CommitRef::new(self.name.clone(), self.kind)
    }

    pub fn display(&self) -> String {
        display_name(&self.name, self.kind)
    }
}

fn display_name(name: &str, kind: RefKind) -> String {
    match kind {
        RefKind::Head => "HEAD".to_owned(),
        RefKind::LocalBranch => name.strip_prefix("refs/heads/").unwrap_or(name).to_owned(),
        RefKind::RemoteTracking => name
            .strip_prefix("refs/remotes/")
            .unwrap_or(name)
            .to_owned(),
        RefKind::Tag => name.strip_prefix("refs/tags/").unwrap_or(name).to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "HistoryEntryFields")]
pub struct HistoryEntry {
    oid: String,
    short_oid: String,
    subject: String,
    author: String,
    authored_at: String,
    authored_seconds: i64,
    parents: Vec<String>,
    refs: Vec<CommitRef>,
}

#[derive(serde::Deserialize)]
struct HistoryEntryFields {
    oid: String,
    subject: String,
    author: String,
    authored_at: String,
    authored_seconds: i64,
    parents: Vec<String>,
    refs: Vec<CommitRef>,
}

impl From<HistoryEntryFields> for HistoryEntry {
    fn from(fields: HistoryEntryFields) -> Self {
        Self {
            short_oid: short(&fields.oid),
            oid: fields.oid,
            subject: fields.subject,
            author: fields.author,
            authored_at: fields.authored_at,
            authored_seconds: fields.authored_seconds,
            parents: fields.parents,
            refs: fields.refs,
        }
    }
}

impl From<&BranchCommit> for HistoryEntry {
    /// A commit of a branch review as the history lists it, with no references.
    fn from(commit: &BranchCommit) -> Self {
        Self {
            short_oid: short(commit.id()),
            oid: commit.id().to_owned(),
            subject: commit.subject().to_owned(),
            author: commit.author().to_owned(),
            authored_at: commit.authored_at().to_owned(),
            authored_seconds: commit.authored_seconds(),
            parents: commit.parents().to_vec(),
            refs: Vec::new(),
        }
    }
}

impl HistoryEntry {
    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn short_oid(&self) -> &str {
        &self.short_oid
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    pub fn authored_seconds(&self) -> i64 {
        self.authored_seconds
    }

    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    pub fn refs(&self) -> &[CommitRef] {
        &self.refs
    }

    pub fn comparison_id(&self) -> ComparisonId {
        commit_comparison_id(&self.oid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "HistoryPageFields")]
pub struct HistoryPage {
    entries: Vec<HistoryEntry>,
    has_more: bool,
    total: usize,
    ref_tips: Vec<RefTip>,
}

#[derive(serde::Deserialize)]
struct HistoryPageFields {
    entries: Vec<HistoryEntry>,
    has_more: bool,
    total: usize,
    ref_tips: Vec<RefTip>,
}

impl TryFrom<HistoryPageFields> for HistoryPage {
    type Error = String;

    fn try_from(fields: HistoryPageFields) -> Result<Self, Self::Error> {
        if fields.total < fields.entries.len() {
            return Err(format!(
                "a history page of {} commits claims {} in all",
                fields.entries.len(),
                fields.total
            ));
        }
        Ok(Self {
            entries: fields.entries,
            has_more: fields.has_more,
            total: fields.total,
            ref_tips: fields.ref_tips,
        })
    }
}

impl HistoryPage {
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn has_more(&self) -> bool {
        self.has_more
    }

    /// The order of every reachable commit is known before the first is read,
    /// so the count costs no commit reads; it is what lets a list be as long
    /// as the history before every row has been read.
    pub fn total(&self) -> usize {
        self.total
    }

    pub fn ref_tips(&self) -> &[RefTip] {
        &self.ref_tips
    }

    #[must_use]
    pub fn with_total_at_most(mut self, most: usize) -> Self {
        self.total = self.total.min(most).max(self.entries.len());
        self
    }

    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            has_more: false,
            total: 0,
            ref_tips: Vec::new(),
        }
    }
}

pub fn read_ref_tips(repository: &git2::Repository) -> Result<Vec<RefTip>, Problem> {
    let mut tips: Vec<RefTip> = Vec::new();
    if let HeadState::Detached { .. } = head_state(repository)? {
        let head = repository
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| Problem::new(format!("`HEAD` could not be read: {error}")))?;
        tips.push(RefTip {
            name: "HEAD".to_owned(),
            kind: RefKind::Head,
            oid: head.id().to_string(),
        });
    }
    for (pattern, kind) in [
        ("refs/heads/*", RefKind::LocalBranch),
        ("refs/remotes/*", RefKind::RemoteTracking),
        ("refs/tags/*", RefKind::Tag),
    ] {
        let references = repository
            .references_glob(pattern)
            .map_err(|error| Problem::new(format!("The references could not be read: {error}")))?;
        let mut named: Vec<(String, String)> = Vec::new();
        for reference in references {
            let reference = reference
                .map_err(|error| Problem::new(format!("A reference could not be read: {error}")))?;
            // A symbolic ref names another ref, not a commit of its own.
            if reference.symbolic_target().ok().flatten().is_some() {
                continue;
            }
            let Ok(name) = reference.name().map(str::to_owned) else {
                continue;
            };
            let Ok(commit) = reference.peel_to_commit() else {
                continue;
            };
            named.push((name, commit.id().to_string()));
        }
        named.sort();
        tips.extend(
            named
                .into_iter()
                .map(|(name, oid)| RefTip { name, kind, oid }),
        );
    }
    Ok(tips)
}

pub fn read_history(
    path: impl AsRef<Path>,
    after: Option<&str>,
    limit: usize,
) -> Result<HistoryPage, Problem> {
    read_history_at(
        path,
        HistoryScope::Visible {
            hidden: &HiddenRefs::new(),
        },
        after,
        limit,
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HiddenRefs {
    names: BTreeSet<String>,
    prefixes: BTreeSet<String>,
}

impl HiddenRefs {
    pub const fn new() -> Self {
        Self {
            names: BTreeSet::new(),
            prefixes: BTreeSet::new(),
        }
    }

    pub fn from_parts(
        names: impl IntoIterator<Item = String>,
        prefixes: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut hidden = Self {
            names: names.into_iter().collect(),
            prefixes: prefixes.into_iter().collect(),
        };
        hidden.drop_redundant();
        hidden
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name) || self.prefixes.iter().any(|prefix| name.starts_with(prefix))
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.prefixes.is_empty()
    }

    pub fn names(&self) -> &BTreeSet<String> {
        &self.names
    }

    pub fn prefixes(&self) -> &BTreeSet<String> {
        &self.prefixes
    }

    pub fn hide_name(&mut self, name: &str) {
        if !self.contains(name) {
            self.names.insert(name.to_owned());
        }
    }

    pub fn hide_prefix(&mut self, prefix: &str) {
        if !self.prefixes.iter().any(|held| prefix.starts_with(held)) {
            self.prefixes.insert(prefix.to_owned());
            self.drop_redundant();
        }
    }

    pub fn show_name<'a>(&mut self, name: &str, known: impl IntoIterator<Item = &'a str>) {
        self.names.remove(name);
        self.open_covering(name, known, |other| other == name);
    }

    pub fn show_prefix<'a>(&mut self, prefix: &str, known: impl IntoIterator<Item = &'a str>) {
        self.names.retain(|name| !name.starts_with(prefix));
        self.prefixes.retain(|held| !held.starts_with(prefix));
        self.open_covering(prefix, known, |other| other.starts_with(prefix));
    }

    fn open_covering<'a>(
        &mut self,
        key: &str,
        known: impl IntoIterator<Item = &'a str>,
        shown: impl Fn(&str) -> bool,
    ) {
        let covering: Vec<String> = self
            .prefixes
            .iter()
            .filter(|held| key.starts_with(held.as_str()))
            .cloned()
            .collect();
        if covering.is_empty() {
            return;
        }
        for held in &covering {
            self.prefixes.remove(held);
        }
        for other in known {
            if !shown(other) && covering.iter().any(|held| other.starts_with(held.as_str())) {
                self.names.insert(other.to_owned());
            }
        }
    }

    pub fn retain_existing<'a>(&mut self, known: impl IntoIterator<Item = &'a str>) -> bool {
        let known: Vec<&str> = known.into_iter().collect();
        let (names, prefixes) = (self.names.len(), self.prefixes.len());
        self.names.retain(|name| known.contains(&name.as_str()));
        self.prefixes.retain(|prefix| {
            let remote = prefix
                .strip_prefix("refs/remotes/")
                .is_some_and(|rest| !rest.is_empty());
            !remote || known.iter().any(|name| name.starts_with(prefix.as_str()))
        });
        (names, prefixes) != (self.names.len(), self.prefixes.len())
    }

    fn drop_redundant(&mut self) {
        let prefixes = self.prefixes.clone();
        self.prefixes.retain(|prefix| {
            !prefixes
                .iter()
                .any(|other| other != prefix && prefix.starts_with(other.as_str()))
        });
        let prefixes = &self.prefixes;
        self.names
            .retain(|name| !prefixes.iter().any(|prefix| name.starts_with(prefix)));
    }
}

#[derive(Clone, Copy, Debug)]
pub enum HistoryScope<'a> {
    Ref(&'a str),
    Visible { hidden: &'a HiddenRefs },
}

pub fn read_history_at(
    path: impl AsRef<Path>,
    scope: HistoryScope<'_>,
    after: Option<&str>,
    limit: usize,
) -> Result<HistoryPage, Problem> {
    let repository = open_repository(path.as_ref())?;
    let limit = limit.clamp(1, MAX_PAGE);
    let Walked { order, ref_tips } = walk(&repository, path.as_ref(), scope)?;
    let Some(order) = order else {
        return Ok(HistoryPage {
            entries: Vec::new(),
            has_more: false,
            total: 0,
            ref_tips,
        });
    };
    let start = start_after(&order, after)?;
    let end = start.saturating_add(limit).min(order.len());
    let tips_at = tips_by_commit(&ref_tips);
    let mut entries = Vec::with_capacity(end - start);
    for &oid in &order[start..end] {
        entries.push(entry_of(&commit_at(&repository, oid)?, &tips_at));
    }
    Ok(HistoryPage {
        entries,
        has_more: end < order.len(),
        total: order.len(),
        ref_tips,
    })
}

/// Every commit of a scope, newest first, and the tips it was read with.
/// `order` is `None` when no ref is left to walk from.
pub(crate) struct Walked {
    pub(crate) order: Option<Arc<[git2::Oid]>>,
    pub(crate) ref_tips: Vec<RefTip>,
}

pub(crate) fn walk(
    repository: &git2::Repository,
    path: &Path,
    scope: HistoryScope<'_>,
) -> Result<Walked, Problem> {
    let ref_tips = read_ref_tips(repository)?;
    let order = match scope {
        HistoryScope::Ref(name) => {
            let unread =
                |error: git2::Error| Problem::new(format!("`{name}` could not be read: {error}"));
            let tip = repository.refname_to_id(name).map_err(unread)?;
            walk_order(repository, path, vec![tip], unread)?
        }
        // The walk is decided by the tips, not by `HEAD`: a checkout whose
        // `HEAD` names a branch that does not exist yet (unborn, or orphaned
        // after a branch was deleted) still has whatever history its other
        // refs reach, and hiding it would claim the object store is empty.
        HistoryScope::Visible { hidden } => {
            let mut pushed: Vec<git2::Oid> = Vec::new();
            // A hidden ref is only not walked *from*: its commits stay when
            // another tip reaches them, which `Revwalk::hide` would not keep.
            for tip in ref_tips.iter().filter(|tip| !hidden.contains(tip.name())) {
                let oid = git2::Oid::from_str(tip.oid()).map_err(|error| {
                    Problem::new(format!("{} names no commit: {error}", tip.name()))
                })?;
                if !pushed.contains(&oid) {
                    pushed.push(oid);
                }
            }
            if pushed.is_empty() {
                return Ok(Walked {
                    order: None,
                    ref_tips,
                });
            }
            walk_order(repository, path, pushed, |error| {
                Problem::new(format!(
                    "The commits reachable from `HEAD` and the repository's refs could not be read: {error}"
                ))
            })?
        }
    };
    Ok(Walked {
        order: Some(order),
        ref_tips,
    })
}

/// Where a read goes on: after the commit the one before ended at.
pub(crate) fn start_after(order: &[git2::Oid], after: Option<&str>) -> Result<usize, Problem> {
    let Some(after) = after else {
        return Ok(0);
    };
    git2::Oid::from_str(after)
        .ok()
        // A shortened id would be read as another one.
        .filter(|oid| oid.to_string() == after)
        .and_then(|after| order.iter().position(|oid| *oid == after))
        .map(|cursor| cursor + 1)
        .ok_or_else(|| {
            Problem::new(
                "The history changed since this page was read; reopen the repository to continue.",
            )
        })
}

pub(crate) fn tips_by_commit(ref_tips: &[RefTip]) -> HashMap<&str, Vec<&RefTip>> {
    let mut tips_at: HashMap<&str, Vec<&RefTip>> = HashMap::new();
    for tip in ref_tips {
        tips_at.entry(tip.oid()).or_default().push(tip);
    }
    tips_at
}

pub(crate) fn commit_at(
    repository: &git2::Repository,
    oid: git2::Oid,
) -> Result<git2::Commit<'_>, Problem> {
    repository
        .find_commit(oid)
        .map_err(|error| Problem::new(format!("Commit {oid} could not be read: {error}")))
}

pub(crate) fn entry_of(
    commit: &git2::Commit<'_>,
    tips_at: &HashMap<&str, Vec<&RefTip>>,
) -> HistoryEntry {
    let id = commit.id().to_string();
    let author = commit.author();
    let when = author.when();
    let mut refs: Vec<CommitRef> = tips_at
        .get(id.as_str())
        .into_iter()
        .flatten()
        .map(|tip| tip.commit_ref())
        .collect();
    refs.sort();
    HistoryEntry {
        short_oid: short(&id),
        parents: commit
            .parent_ids()
            .map(|parent| parent.to_string())
            .collect(),
        oid: id,
        subject: subject_of(commit),
        author: author.name().unwrap_or("unknown author").to_owned(),
        authored_at: format_timestamp(when.seconds(), when.offset_minutes()),
        authored_seconds: when.seconds(),
        refs,
    }
}

/// The whole order below some tips, kept because libgit2 sorts every reachable
/// commit before it yields the first: without it each page costs the history.
struct KeptOrder {
    repository: PathBuf,
    /// As pushed: the order of equally old commits follows it.
    tips: Vec<git2::Oid>,
    order: Arc<[git2::Oid]>,
}

/// The whole graph, and the one ref a reader may be looking at instead.
const KEPT_ORDERS: usize = 2;

static ORDERS: Mutex<Vec<KeptOrder>> = Mutex::new(Vec::new());

fn walk_order(
    repository: &git2::Repository,
    path: &Path,
    tips: Vec<git2::Oid>,
    unread: impl Fn(git2::Error) -> Problem,
) -> Result<Arc<[git2::Oid]>, Problem> {
    let keeps = !parents_can_change(repository);
    if keeps {
        let mut kept = ORDERS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = kept
            .iter()
            .position(|held| held.repository == repository.commondir() && held.tips == tips)
        {
            let held = kept.remove(at);
            let order = Arc::clone(&held.order);
            kept.push(held);
            return Ok(order);
        }
    }
    // libgit2 reads a shallow boundary when it opens a repository, so one that
    // went away since is still in `repository`: an order to keep is walked in a
    // repository opened after the check.
    let opened = keeps.then(|| open_repository(path)).transpose()?;
    let walked = opened.as_ref().unwrap_or(repository);
    let mut walk = walked
        .revwalk()
        .map_err(|error| Problem::new(format!("The history could not be walked: {error}")))?;
    // Newest first, with parents kept after their children so a page boundary
    // never lands inside one commit's own chain out of order.
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(|error| Problem::new(format!("The history could not be sorted: {error}")))?;
    for tip in &tips {
        walk.push(*tip).map_err(&unread)?;
    }
    let order: Arc<[git2::Oid]> = walk
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| Problem::new(format!("A commit could not be read: {error}")))?
        .into();
    if keeps && !parents_can_change(walked) {
        let mut kept = ORDERS.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= KEPT_ORDERS {
            kept.remove(0);
        }
        kept.push(KeptOrder {
            repository: repository.commondir().to_path_buf(),
            tips,
            order: Arc::clone(&order),
        });
    }
    Ok(order)
}

/// A commit never changes, but a shallow boundary or a graft replaces its
/// parents, and either can move while the tips stay.
pub(crate) fn parents_can_change(repository: &git2::Repository) -> bool {
    let common = repository.commondir();
    repository.is_shallow()
        || common.join("shallow").exists()
        || common.join("info/grafts").exists()
}

/// How many commits one [`count_files`] takes.
pub const MAX_FILE_COUNTS: usize = 256;

/// How many files each commit changed from its first parent, as its comparison
/// lists them, in the order asked; `None` for one that could not be read.
///
/// It is not part of the history's own read: comparing two trees and finding
/// renames takes milliseconds a commit, which a page of history would wait on.
pub fn count_files(
    path: impl AsRef<Path>,
    commits: &[String],
) -> Result<Vec<Option<usize>>, Problem> {
    if commits.len() > MAX_FILE_COUNTS {
        return Err(Problem::new(format!(
            "The files of {} commits were asked for at once; {MAX_FILE_COUNTS} is the most.",
            commits.len()
        )));
    }
    let repository = open_repository(path.as_ref())?;
    Ok(commits
        .iter()
        .map(|oid| files_changed(&repository, oid).ok())
        .collect())
}

fn files_changed(repository: &git2::Repository, oid: &str) -> Result<usize, git2::Error> {
    let commit = repository.find_commit(git2::Oid::from_str(oid)?)?;
    let baseline = match commit.parent_count() {
        0 => None,
        _ => Some(commit.parent(0)?.tree()?),
    };
    let diff = crate::commit::diff_against(repository, baseline.as_ref(), &commit.tree()?)?;
    Ok(diff.deltas().len())
}

pub(crate) fn subject_of(commit: &git2::Commit<'_>) -> String {
    match commit.summary() {
        Ok(Some(summary)) => summary.to_owned(),
        _ => message_text(commit).lines().next().unwrap_or("").to_owned(),
    }
}

pub(crate) fn message_text(commit: &git2::Commit<'_>) -> String {
    commit
        .message()
        .map(str::to_owned)
        .unwrap_or_else(|_| String::from_utf8_lossy(commit.message_bytes()).into_owned())
}
