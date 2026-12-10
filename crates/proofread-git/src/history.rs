//! Bounded, incremental history: one page of the graph the repository holds.
//!
//! A repository with a long history must not be read into memory at once. The
//! adapter walks commits newest first, returns at most one page, and says
//! whether another page exists. The caller asks for the next page by naming the
//! last commit it received, so paging is anchored to a commit identity rather
//! than to a count that a concurrent ref change could shift.
//!
//! # Which commits the graph covers
//!
//! Every tip that is already on disk: `HEAD`, every local branch, and every
//! locally cached remote-tracking ref. The walk is one `git_revwalk` starting
//! from those tips, so the rows are the real topology — merges keep both
//! parents — instead of whatever is reachable from the checked-out branch
//! alone. Nothing is fetched, and no ref is read into existence: a
//! remote-tracking ref that is not in the local ref store simply does not
//! appear. Refs the reviewer hid are left out of the starting tips, so the
//! commits only they reach drop out and every shared commit stays.

use std::collections::BTreeSet;
use std::path::Path;

use proofread_comparison::ComparisonId;

use crate::HeadState;
use crate::commit_comparison_id;
use crate::open::{head_state, open_repository, short};
use crate::problem::Problem;
use crate::time::format_timestamp;

/// How many commits one history page holds.
pub const HISTORY_PAGE_SIZE: usize = 50;

/// The most commits one request may ask for.
///
/// A reader who drags the history's scrollbar far down asks for every commit
/// above the rows in view in one read, so the bound is generous: one walk of
/// that many commits, rather than one walk per page.
const MAX_PAGE: usize = 20_000;

/// What kind of reference names a commit.
///
/// A local branch and a remote-tracking branch can name the same commit and are
/// still different facts: only the checked-out branch can be checked out here,
/// and a remote-tracking ref is review-only. `HEAD` appears as its own kind when
/// it points at a commit directly, because then no branch names that commit.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum RefKind {
    /// `HEAD` itself, when it points at a commit rather than at a branch.
    Head,
    /// A branch in this repository.
    LocalBranch,
    /// A locally cached remote-tracking branch.
    RemoteTracking,
    /// A tag, lightweight or annotated, named by the commit it peels to.
    Tag,
}

/// One reference that names a commit.
///
/// The name is the full reference name — `refs/heads/main`,
/// `refs/remotes/origin/release`, `refs/tags/v1.0` — because that is the
/// reference's identity. [`Self::display`] is the shortened form a row shows.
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

    /// The full reference name, which is this reference's identity.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What kind of reference this is.
    pub fn kind(&self) -> RefKind {
        self.kind
    }

    /// The short form shown beside a commit: `main`, `origin/release`, `v1.0`,
    /// `HEAD`.
    pub fn display(&self) -> String {
        display_name(&self.name, self.kind)
    }
}

/// One of the repository's references and the commit it names.
///
/// The list is read with the history, so the workspace can navigate to a tip
/// whose own row has not been read yet.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RefTip {
    name: String,
    kind: RefKind,
    oid: String,
}

impl RefTip {
    /// The full reference name, which is this reference's identity.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What kind of reference this is.
    pub fn kind(&self) -> RefKind {
        self.kind
    }

    /// The full commit id this reference names.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// The abbreviated commit id, as Git displays it.
    pub fn short_oid(&self) -> String {
        self.oid.chars().take(7).collect()
    }

    /// The reference as a [`CommitRef`], for a row that names it.
    pub fn commit_ref(&self) -> CommitRef {
        CommitRef::new(self.name.clone(), self.kind)
    }

    /// The short form shown in the workspace: `main`, `origin/release`, `HEAD`.
    pub fn display(&self) -> String {
        display_name(&self.name, self.kind)
    }
}

/// The short form of a reference name.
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

/// One commit row: its identity, its message's first line, its author, the
/// parents the graph draws edges to, and the refs whose tip it is.
///
/// Its abbreviated id is derived again from the full one when it is read.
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

/// A [`HistoryEntry`]'s fields as they are read.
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

impl HistoryEntry {
    /// The full commit identity.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// The abbreviated commit identity shown in the row.
    pub fn short_oid(&self) -> &str {
        &self.short_oid
    }

    /// The commit's first message line.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Who authored the commit.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// When the commit was authored, in its own timezone.
    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    /// When the commit was authored, as seconds since the Unix epoch, for
    /// reading its age.
    pub fn authored_seconds(&self) -> i64 {
        self.authored_seconds
    }

    /// The full commit ids this commit's edges lead to, first parent first.
    ///
    /// Empty for a root commit. A merge names every parent, in the order Git
    /// recorded them, so the graph keeps the merge rather than flattening it.
    pub fn parents(&self) -> &[String] {
        &self.parents
    }

    /// The references that name this commit directly, in a stable order.
    pub fn refs(&self) -> &[CommitRef] {
        &self.refs
    }

    /// The comparison identity this commit is reviewed under.
    pub fn comparison_id(&self) -> ComparisonId {
        commit_comparison_id(&self.oid)
    }
}

/// One bounded page of history, newest first.
///
/// A serialized page that counts fewer commits in all than it carries is
/// refused when it is read.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "HistoryPageFields")]
pub struct HistoryPage {
    entries: Vec<HistoryEntry>,
    has_more: bool,
    total: usize,
    ref_tips: Vec<RefTip>,
}

/// A [`HistoryPage`]'s fields as they are read, before they are checked.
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
    /// The commits on this page, newest first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// Whether commits remain after this page.
    pub fn has_more(&self) -> bool {
        self.has_more
    }

    /// How many commits the history holds in all: those above this page, on
    /// it, and below it.
    ///
    /// The sorted walk visits every reachable commit before it yields the
    /// first, so the count costs no commit reads; it is what lets a list be as
    /// long as the history before every row has been read.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Every reference the repository holds and the commit it names.
    ///
    /// Reading a page re-reads them, so a page that arrives after a ref moved
    /// carries the current answer rather than the one the first page saw.
    pub fn ref_tips(&self) -> &[RefTip] {
        &self.ref_tips
    }

    /// The page with its total held to at most `most` (never below the
    /// commits the page carries), for a count a peer made up.
    #[must_use]
    pub fn with_total_at_most(mut self, most: usize) -> Self {
        self.total = self.total.min(most).max(self.entries.len());
        self
    }

    /// A page with no commits.
    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            has_more: false,
            total: 0,
            ref_tips: Vec::new(),
        }
    }
}

/// Every reference that names a commit, with its target.
///
/// `HEAD` is listed separately only when it points at a commit directly; when
/// it is attached to a branch, that branch's own entry already names the same
/// commit. Symbolic remote aliases such as `refs/remotes/origin/HEAD` are left
/// out: they name another entry, and the history must not claim a second ref
/// for one commit. A tag is listed under the commit it peels to, so an annotated
/// tag names its commit, not the tag object; a tag of a tree or blob names no
/// commit and is left out.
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

/// Read one page of commits reachable from every available tip, newest first.
///
/// This is [`read_history_at`] with no explicit target: the workspace's default
/// history. A root commit's parents are not followed, and paging works exactly
/// as the explicit form does.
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

/// The refs the reviewer hid from the graph: full ref names, and prefixes that
/// hide a whole group (`refs/remotes/origin/`).
///
/// A ref is hidden when its name is in the set or starts with a hidden prefix,
/// so hiding a group stays small however many refs it holds, and a ref created
/// later under a hidden prefix starts hidden.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HiddenRefs {
    names: BTreeSet<String>,
    prefixes: BTreeSet<String>,
}

impl HiddenRefs {
    /// Nothing hidden.
    pub const fn new() -> Self {
        Self {
            names: BTreeSet::new(),
            prefixes: BTreeSet::new(),
        }
    }

    /// Hide these names and prefixes. A name under a hidden prefix is dropped,
    /// since the prefix already hides it.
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

    /// Whether `name` is hidden: named, or under a hidden prefix.
    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name) || self.prefixes.iter().any(|prefix| name.starts_with(prefix))
    }

    /// Whether nothing is hidden.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.prefixes.is_empty()
    }

    /// The refs hidden by their own full name.
    pub fn names(&self) -> &BTreeSet<String> {
        &self.names
    }

    /// The prefixes that hide every ref under them.
    pub fn prefixes(&self) -> &BTreeSet<String> {
        &self.prefixes
    }

    /// Hide one ref by its full name.
    pub fn hide_name(&mut self, name: &str) {
        if !self.contains(name) {
            self.names.insert(name.to_owned());
        }
    }

    /// Hide every ref under `prefix`, now or later, and forget the names and
    /// narrower prefixes it makes redundant.
    pub fn hide_prefix(&mut self, prefix: &str) {
        if !self.prefixes.iter().any(|held| prefix.starts_with(held)) {
            self.prefixes.insert(prefix.to_owned());
            self.drop_redundant();
        }
    }

    /// Show one ref. When a prefix hides it, that prefix is dropped and every
    /// other ref in `known` it hid is kept hidden by name.
    pub fn show_name<'a>(&mut self, name: &str, known: impl IntoIterator<Item = &'a str>) {
        self.names.remove(name);
        self.open_covering(name, known, |other| other == name);
    }

    /// Show every ref under `prefix`. When a wider prefix hides the group, it
    /// is dropped and every ref in `known` outside `prefix` that it hid is kept
    /// hidden by name.
    pub fn show_prefix<'a>(&mut self, prefix: &str, known: impl IntoIterator<Item = &'a str>) {
        self.names.retain(|name| !name.starts_with(prefix));
        self.prefixes.retain(|held| !held.starts_with(prefix));
        self.open_covering(prefix, known, |other| other.starts_with(prefix));
    }

    /// Drop the prefixes that hide `key`, keeping hidden by name the `known`
    /// refs they covered, except those `shown` says are the ones opened.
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

    /// Forget what no longer exists: names not in `known`, and a prefix under
    /// a remote with no ref in `known`. `refs/heads/`, `refs/remotes/` and
    /// other groups stay.
    ///
    /// Returns whether anything was forgotten.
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

/// Which commits a history read walks.
#[derive(Clone, Copy, Debug)]
pub enum HistoryScope<'a> {
    /// One ref's own commits, by its full name (`refs/heads/main`): an explicit
    /// inspection, never every other tip on disk.
    Ref(&'a str),
    /// The workspace's graph: every tip on disk except the refs the reviewer
    /// hid, by full name or group prefix. A commit that a visible tip also reaches stays; only
    /// what hidden refs alone reach drops out. `HEAD` is hidden only by name
    /// when it is detached.
    Visible {
        /// What the reviewer hid. Names that no longer exist are ignored.
        hidden: &'a HiddenRefs,
    },
}

/// Read one page of the history `scope` names.
///
/// Inspecting a ref ([`HistoryScope::Ref`]) reads that ref's own commits — it
/// never checks the ref out, creates a branch, fetches, or moves `HEAD`; only
/// the walk's starting tips change. The visible graph
/// ([`HistoryScope::Visible`]) walks from the tips that are not hidden, so a
/// hidden ref never removes a commit another tip still reaches.
///
/// `after` is the last commit of the previous page: the walk resumes below it,
/// so paging never repeats or skips a row while the history is unchanged. A
/// cursor that no longer exists — the history was rewritten — is reported
/// rather than silently restarting at the first page.
pub fn read_history_at(
    path: impl AsRef<Path>,
    scope: HistoryScope<'_>,
    after: Option<&str>,
    limit: usize,
) -> Result<HistoryPage, Problem> {
    let repository = open_repository(path.as_ref())?;
    let limit = limit.clamp(1, MAX_PAGE);
    let ref_tips = read_ref_tips(&repository)?;
    let mut walk = repository
        .revwalk()
        .map_err(|error| Problem::new(format!("The history could not be walked: {error}")))?;
    // Newest first, with parents kept after their children so a page boundary
    // never lands inside one commit's own chain out of order.
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(|error| Problem::new(format!("The history could not be sorted: {error}")))?;
    match scope {
        // An explicitly inspected ref is a scope of its own: exactly that ref's
        // commits, never every other tip on disk.
        HistoryScope::Ref(name) => {
            walk.push_ref(name)
                .map_err(|error| Problem::new(format!("`{name}` could not be read: {error}")))?;
        }
        // One walk from every tip the repository already holds. Duplicate
        // targets — a local branch and its remote-tracking ref at the same
        // commit — are pushed once; they still appear as two labels on the
        // commit's row below.
        //
        // The walk is decided by the tips, not by `HEAD`: a checkout whose
        // `HEAD` names a branch that does not exist yet (unborn, or orphaned
        // after a branch was deleted) still has whatever history its other
        // refs reach, and hiding it would claim the object store is empty. Only
        // a repository with no tip at all has nothing to read. A `HEAD` that
        // exists but cannot be read or resolved is still a failure, reported as
        // one by `head_state`.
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
                // No reference names a commit: an unborn checkout with nothing
                // else in it, or every tip hidden. That is an empty history, not
                // a failure.
                return Ok(HistoryPage {
                    entries: Vec::new(),
                    has_more: false,
                    total: 0,
                    ref_tips,
                });
            }
            for oid in &pushed {
                walk.push(*oid).map_err(|error| {
                    Problem::new(format!(
                        "The commits reachable from `HEAD` and the repository's refs could not be read: {error}"
                    ))
                })?;
            }
        }
    }
    let mut entries = Vec::with_capacity(limit.min(HISTORY_PAGE_SIZE));
    let mut passed_cursor = after.is_none();
    let mut cursor_seen = after.is_none();
    let mut has_more = false;
    let mut total = 0;
    for next in walk {
        let oid =
            next.map_err(|error| Problem::new(format!("A commit could not be read: {error}")))?;
        total += 1;
        // Below the page only the count is wanted: no commit is looked up.
        if has_more {
            continue;
        }
        let id = oid.to_string();
        if !passed_cursor {
            if after == Some(id.as_str()) {
                passed_cursor = true;
                cursor_seen = true;
            }
            continue;
        }
        if entries.len() == limit {
            has_more = true;
            continue;
        }
        let commit = repository
            .find_commit(oid)
            .map_err(|error| Problem::new(format!("Commit {id} could not be read: {error}")))?;
        let author = commit.author();
        let mut refs: Vec<CommitRef> = ref_tips
            .iter()
            .filter(|tip| tip.oid() == id)
            .map(RefTip::commit_ref)
            .collect();
        refs.sort();
        entries.push(HistoryEntry {
            short_oid: short(&id),
            parents: commit
                .parent_ids()
                .map(|parent| parent.to_string())
                .collect(),
            oid: id,
            subject: subject_of(&commit),
            author: author.name().unwrap_or("unknown author").to_owned(),
            authored_at: {
                let when = author.when();
                format_timestamp(when.seconds(), when.offset_minutes())
            },
            authored_seconds: author.when().seconds(),
            refs,
        });
    }
    if !cursor_seen {
        return Err(Problem::new(
            "The history changed since this page was read; reopen the repository to continue.",
        ));
    }
    Ok(HistoryPage {
        entries,
        has_more,
        total,
        ref_tips,
    })
}

/// A commit's first message line, which is what a history row shows.
pub(crate) fn subject_of(commit: &git2::Commit<'_>) -> String {
    match commit.summary() {
        Ok(Some(summary)) => summary.to_owned(),
        _ => message_text(commit).lines().next().unwrap_or("").to_owned(),
    }
}

/// A commit's whole message, falling back to a lossy decode of non-UTF-8 bytes.
pub(crate) fn message_text(commit: &git2::Commit<'_>) -> String {
    commit
        .message()
        .map(str::to_owned)
        .unwrap_or_else(|_| String::from_utf8_lossy(commit.message_bytes()).into_owned())
}
