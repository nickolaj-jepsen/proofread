//! One file's history across every reachable commit, bounded and rename-aware.
//!
//! A review shows one file in one comparison. Following that file asks a
//! different question: which commits reachable from the repository's tips
//! touched it, newest first, and what was it called at each of them? This
//! module answers that question without checking anything out, fetching, or
//! reading the working tree, and without ever guessing that a different file
//! with a similar name is the same file.
//!
//! # Which commits are matches
//!
//! The walk covers the same graph as [`crate::read_history`]: `HEAD`, every
//! local branch, and every locally cached remote-tracking ref, newest first. A
//! commit is a match when its own tree differs from its **first parent** at one
//! of the names the followed file has there — the same baseline
//! [`crate::read_commit`] compares against, which is also the comparison the
//! history row selects. A root commit is compared with Git's empty tree. A
//! merge is therefore listed when the merge itself changed the followed file
//! relative to its first parent, and a merge that merely carried an unchanged
//! file is not.
//!
//! The file's lineage is followed backwards along **every** parent edge, so a
//! commit on a merged side branch is a match too: it is judged by its own first
//! parent, like any other commit. Reaching a side branch never invents a name;
//! it only continues the names the file really had on that side.
//!
//! # Renames, and what is deliberately not guessed
//!
//! Rename detection uses exactly the bounded policy of the commit review
//! ([`crate::commit::diff_against`]): a content similarity pass only when every
//! added and deleted candidate is within [`crate::MAX_TEXT_SIDE_BYTES`],
//! otherwise exact object-id matches only. A detected rename moves the tracked
//! name to its source for older commits and is reported as a path transition
//! (old raw path → new raw path) on the rename's own row.
//!
//! Two cases are reported honestly instead of being guessed:
//!
//! - a commit that **adds** the tracked name ends the lineage there. An older
//!   file that merely had the same path is a different file, so its commits do
//!   not appear;
//! - an **undetected** rename is a deletion plus an addition. The deletion's
//!   older history is followed at the old name, and the addition's newer history
//!   at the new name, but the two are never silently joined.
//!
//! A name that the newest commits no longer mention is still carried backwards
//! across the commits that do not touch it, up to the commit that changed it, so
//! a file deleted or renamed away some time ago keeps the history it had. When
//! that change is a rename, the rename's own row shows the transition (for
//! example `docs/readme.md` → `docs/guide.md`); commits that only touch the
//! newer name are found by following the newer name. Across a merge, a name one
//! parent edge explains is not searched on the other edges, so the side that
//! never had the file cannot contribute an older, unrelated file at that path.
//!
//! A path no reachable commit touches yields an empty page, never a row for a
//! similarly named file. A parent **tree** that cannot be read — an incomplete
//! local cache — ends the lineage through that edge for the same reason: the
//! adapter cannot claim which older commits belong to the file, so it reports
//! no match rather than a guessed one. A **commit** object the walk itself
//! cannot read is different: it is a failed read, reported like any other.
//!
//! # Identity
//!
//! Git paths are bytes. [`FileHistoryPath`] keeps the raw bytes as its identity
//! and the adapter's lossless escaped display string beside them, so two
//! distinct byte paths can never be followed as one file and a path shown by
//! [`proofread_comparison::Comparison`] round-trips exactly. [`FileHistoryChange::file`] is
//! derived the same way the commit review derives a
//! [`proofread_comparison::FileId`], from the raw path pair itself, so it selects
//! that file in the commit's own first-parent comparison.
//!
//! # Bounds
//!
//! One request reads one page. [`FILE_HISTORY_LIMIT`] is the default and
//! [`MAX_FILE_HISTORY_LIMIT`] the hard cap; the page reports the effective
//! limit and whether more matching commits exist, so a caller can state both
//! facts. Lineage state is kept only for commits the walk has not reached yet
//! and is dropped as each one is read, so memory follows the live frontier of
//! the walk rather than the whole history.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use proofread_comparison::{ComparisonId, FileId};

use crate::Problem;
use crate::commit::{diff_against, display_path, file_id};
use crate::commit_comparison_id;
use crate::history::{read_ref_tips, subject_of};
use crate::open::{open_repository, short};
use crate::time::format_timestamp;

/// How many matching commits one file-history request returns by default.
pub const FILE_HISTORY_LIMIT: usize = 100;

/// The most matching commits one request may ask for.
pub const MAX_FILE_HISTORY_LIMIT: usize = 500;

/// A file path as Git really stores it, with the adapter's display form.
///
/// Git paths are bytes, and two distinct byte paths must never be followed as
/// one file. Equality, ordering, and hashing are therefore over the raw bytes;
/// [`Self::display`] is the same lossless escaped form a
/// [`proofread_comparison::Comparison`] shows, so a path taken from a row can be
/// passed back here and compared with this identity.
///
/// Its serialized form is the display form alone, and the bytes are parsed
/// back from it when it is read, so the two can never disagree.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileHistoryPath {
    raw: Vec<u8>,
    display: String,
}

impl FileHistoryPath {
    /// A path identity from the exact bytes Git stores.
    pub fn from_raw(raw: impl Into<Vec<u8>>) -> Self {
        let raw = raw.into();
        let display = display_path(Path::new(OsStr::from_bytes(&raw)));
        Self { raw, display }
    }

    /// A path identity from the escaped display form the review model shows.
    ///
    /// This is the inverse of the adapter's lossless path escaping: a string
    /// this adapter produced for a [`proofread_comparison::Comparison`] always parses back to
    /// the bytes it came from. `None` means the text is not such a path — an
    /// unknown escape or a truncated `\NNN` — and no file may be followed from
    /// it.
    pub fn from_display(display: &str) -> Option<Self> {
        raw_from_display(display).map(Self::from_raw)
    }

    /// The raw bytes Git stores for this path.
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The lossless display form, identical to the comparison's path string.
    pub fn display(&self) -> &str {
        &self.display
    }
}

impl serde::Serialize for FileHistoryPath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.display)
    }
}

impl<'de> serde::Deserialize<'de> for FileHistoryPath {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let display = String::deserialize(deserializer)?;
        Self::from_display(&display).ok_or_else(|| {
            serde::de::Error::custom(format!("`{display}` is not a file path Git stores"))
        })
    }
}

impl std::fmt::Display for FileHistoryPath {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.display)
    }
}

/// Decode the adapter's escaped display form back to raw path bytes.
///
/// Every `\` in a display path introduces exactly one escape (`\\`, `\"`, or a
/// three-digit octal byte), so the inverse is unambiguous. Anything else is not
/// a display path this adapter produced.
fn raw_from_display(display: &str) -> Option<Vec<u8>> {
    let mut raw = Vec::with_capacity(display.len());
    let mut bytes = display.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            raw.push(byte);
            continue;
        }
        match bytes.next()? {
            b'\\' => raw.push(b'\\'),
            b'"' => raw.push(b'"'),
            first @ b'0'..=b'7' => {
                let second = bytes.next()?;
                let third = bytes.next()?;
                if !(b'0'..=b'7').contains(&second) || !(b'0'..=b'7').contains(&third) {
                    return None;
                }
                let value = u16::from(first - b'0') * 64
                    + u16::from(second - b'0') * 8
                    + u16::from(third - b'0');
                let value = u8::try_from(value).ok()?;
                raw.push(value);
            }
            _ => return None,
        }
    }
    Some(raw)
}

/// What one commit did to the followed file.
///
/// The kinds mirror [`proofread_comparison::FileStatus`], so a row can say "renamed"
/// or "deleted" in the same words the review uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum FileHistoryChangeKind {
    /// The commit introduced the file at this path.
    Added,
    /// The commit changed the file's content or mode at the same path.
    Modified,
    /// The commit removed the file.
    Deleted,
    /// The commit moved the file from [`FileHistoryChange::previous_path`] to
    /// [`FileHistoryChange::path`].
    Renamed,
    /// The commit changed only the file's mode, over identical content.
    ModeChanged,
}

/// One path transition the followed file had in one commit.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileHistoryChange {
    kind: FileHistoryChangeKind,
    previous: Option<FileHistoryPath>,
    path: FileHistoryPath,
    file: FileId,
}

impl FileHistoryChange {
    /// What happened to the file.
    pub fn kind(&self) -> FileHistoryChangeKind {
        self.kind
    }

    /// The name the file had at this commit.
    ///
    /// For a deletion it is the name that was removed; a following rename moves
    /// to the new name, so this is always the name to show for the row.
    pub fn path(&self) -> &FileHistoryPath {
        &self.path
    }

    /// The name the file had just before a detected rename, and only then.
    pub fn previous_path(&self) -> Option<&FileHistoryPath> {
        self.previous.as_ref()
    }

    /// The file's identity in this commit's own comparison.
    ///
    /// It is derived from the raw path pair the way [`crate::read_commit`]
    /// derives it, so it selects this file when that commit's default
    /// (first-parent) comparison is shown.
    pub fn file(&self) -> &FileId {
        &self.file
    }
}

/// One commit that touched the followed file.
///
/// A serialized entry with no change is refused when it is read, and its
/// abbreviated id is derived again from the full one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "FileHistoryEntryFields")]
pub struct FileHistoryEntry {
    oid: String,
    short_oid: String,
    subject: String,
    author: String,
    authored_at: String,
    changes: Vec<FileHistoryChange>,
}

/// A [`FileHistoryEntry`]'s fields as they are read, before they are checked.
#[derive(serde::Deserialize)]
struct FileHistoryEntryFields {
    oid: String,
    subject: String,
    author: String,
    authored_at: String,
    changes: Vec<FileHistoryChange>,
}

impl TryFrom<FileHistoryEntryFields> for FileHistoryEntry {
    type Error = String;

    fn try_from(fields: FileHistoryEntryFields) -> Result<Self, Self::Error> {
        if fields.changes.is_empty() {
            return Err(format!(
                "file-history entry {} names no change to the file",
                fields.oid
            ));
        }
        Ok(Self {
            short_oid: short(&fields.oid),
            oid: fields.oid,
            subject: fields.subject,
            author: fields.author,
            authored_at: fields.authored_at,
            changes: fields.changes,
        })
    }
}

impl FileHistoryEntry {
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

    /// The comparison identity this commit is reviewed under.
    ///
    /// It is the same identity a history row carries, so a followed row can
    /// select that commit's comparison.
    pub fn comparison_id(&self) -> ComparisonId {
        commit_comparison_id(&self.oid)
    }

    /// Every path transition this commit made to the followed file.
    ///
    /// Almost always one. A merge can genuinely touch the file along two
    /// different names it inherited from both sides; then every transition is
    /// here, in Git's delta order. The convenience accessors below describe the
    /// first one.
    pub fn changes(&self) -> &[FileHistoryChange] {
        &self.changes
    }

    /// The name the file had at this commit.
    pub fn path(&self) -> &FileHistoryPath {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .path()
    }

    /// The name the file had just before a detected rename, and only then.
    pub fn previous_path(&self) -> Option<&FileHistoryPath> {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .previous_path()
    }

    /// What this commit did to the file.
    pub fn change(&self) -> FileHistoryChangeKind {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .kind()
    }

    /// The file's identity in this commit's own comparison.
    pub fn file(&self) -> &FileId {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .file()
    }
}

/// One bounded page of a file's history, newest first.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileHistoryPage {
    entries: Vec<FileHistoryEntry>,
    truncated: bool,
    limit: usize,
}

impl FileHistoryPage {
    /// The matching commits on this page, newest first.
    pub fn entries(&self) -> &[FileHistoryEntry] {
        &self.entries
    }

    /// Whether more matching commits exist beyond this page.
    ///
    /// It is decided by finding one more match, not by guessing from the walk,
    /// so a page that stops exactly at the end of history is not "truncated".
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The limit this page was actually read with, after clamping.
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Whether no reachable commit touched the path.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Read one page of a file's history from every available tip, newest first.
///
/// This is [`read_file_history_after`] with no cursor.
pub fn read_file_history(
    repository: impl AsRef<Path>,
    file: &FileHistoryPath,
    limit: usize,
) -> Result<FileHistoryPage, Problem> {
    read_file_history_after(repository, file, None, limit)
}

/// Read one page of a file's history, continuing below an earlier page.
///
/// `after` is the last entry of the previous page: the walk skips down to that
/// commit and resumes below it, so paging neither repeats nor skips a match
/// while the history is unchanged. A cursor that is no longer reachable — the
/// history was rewritten or the commit is gone — is reported rather than
/// silently restarting at the first page.
///
/// The limit is clamped to `1..=MAX_FILE_HISTORY_LIMIT`.
pub fn read_file_history_after(
    repository: impl AsRef<Path>,
    file: &FileHistoryPath,
    after: Option<&str>,
    limit: usize,
) -> Result<FileHistoryPage, Problem> {
    let repository = open_repository(repository.as_ref())?;
    let limit = limit.clamp(1, MAX_FILE_HISTORY_LIMIT);

    // The same tips as the workspace's history, so a followed file sees the
    // commits the history pane can select. Nothing is fetched or checked out.
    let ref_tips = read_ref_tips(&repository)?;
    let mut walk = repository.revwalk().map_err(|error| {
        Problem::new(format!("The file's history could not be walked: {error}"))
    })?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(|error| {
            Problem::new(format!("The file's history could not be sorted: {error}"))
        })?;
    let mut tips: Vec<git2::Oid> = Vec::new();
    for tip in &ref_tips {
        let oid = git2::Oid::from_str(tip.oid())
            .map_err(|error| Problem::new(format!("{} names no commit: {error}", tip.name())))?;
        if !tips.contains(&oid) {
            tips.push(oid);
        }
    }
    if tips.is_empty() {
        // No reference names a commit: an unborn checkout with nothing else in
        // it. That is an empty history, not a failure.
        return Ok(FileHistoryPage {
            entries: Vec::new(),
            truncated: false,
            limit,
        });
    }
    for oid in &tips {
        walk.push(*oid).map_err(|error| {
            Problem::new(format!(
                "The commits that could name the file's history could not be read: {error}"
            ))
        })?;
    }

    // Every tip starts out watching the queried name. A tip that does not hold
    // it still starts there, so a file deleted from the newest commit keeps its
    // history: the deletion is the transition that continues the lineage into
    // the parent.
    let seed: BTreeSet<Vec<u8>> = std::iter::once(file.raw().to_vec()).collect();
    let mut watch: HashMap<git2::Oid, BTreeSet<Vec<u8>>> =
        tips.iter().map(|oid| (*oid, seed.clone())).collect();

    let mut entries: Vec<FileHistoryEntry> = Vec::new();
    let mut passed_cursor = after.is_none();
    let mut cursor_seen = after.is_none();
    let mut truncated = false;

    for next in walk {
        let oid =
            next.map_err(|error| Problem::new(format!("A commit could not be read: {error}")))?;
        let id = oid.to_string();
        let is_cursor = after == Some(id.as_str());
        if is_cursor {
            passed_cursor = true;
            cursor_seen = true;
        }
        // The lineage state for this commit is not needed once it has been
        // read, so it is removed as the walk reaches it.
        let watched = watch.remove(&oid).unwrap_or_default();
        if watched.is_empty() {
            continue;
        }
        let commit = repository
            .find_commit(oid)
            .map_err(|error| Problem::new(format!("Commit {id} could not be read: {error}")))?;
        let tree = commit.tree().map_err(|error| {
            Problem::new(format!("Commit {id}'s tree could not be read: {error}"))
        })?;
        let parent_ids: Vec<git2::Oid> = commit.parent_ids().collect();

        // One edge per readable parent. The diffs are kept until every edge has
        // been read, because whether an absent name may be searched further
        // back depends on whether any other edge explained it.
        let mut edges: Vec<ParentEdge<'_>> = Vec::new();
        let mut mentioned: HashSet<Vec<u8>> = HashSet::new();
        for (index, parent_id) in parent_ids.iter().enumerate() {
            // Only a parent whose tree this repository really holds can say
            // what the older name was. A missing parent object ends the
            // lineage through that edge instead of inventing older matches.
            let Some(parent_tree) = commit
                .parent(index)
                .ok()
                .and_then(|parent| parent.tree().ok())
            else {
                continue;
            };
            let present = holds_any(&tree, &watched) || holds_any(&parent_tree, &watched);
            let diff = if present {
                let diff =
                    diff_against(&repository, Some(&parent_tree), &tree).map_err(|error| {
                        Problem::new(format!(
                            "Commit {id}'s changes to the followed file could not be compared: {error}"
                        ))
                    })?;
                for delta in diff.deltas() {
                    for path in [delta.old_file().path(), delta.new_file().path()]
                        .into_iter()
                        .flatten()
                    {
                        let raw = path.as_os_str().as_bytes();
                        if watched.contains(raw) {
                            mentioned.insert(raw.to_vec());
                        }
                    }
                }
                // A commit is judged by its first parent only: that is the
                // baseline its review comparison uses. Other edges only carry
                // the lineage into a merged side branch.
                if index == 0 && passed_cursor && !is_cursor {
                    let changes = changes_in(&diff, &watched);
                    if !changes.is_empty() {
                        if entries.len() == limit {
                            truncated = true;
                        } else {
                            entries.push(entry_of(&commit, &id, changes));
                        }
                    }
                }
                Some(diff)
            } else {
                None
            };
            edges.push(ParentEdge {
                oid: *parent_id,
                tree: parent_tree,
                diff,
            });
        }
        if truncated {
            break;
        }

        for edge in &edges {
            let (decided, mut inherited) = match &edge.diff {
                Some(diff) => inherited_from_diff(diff, &watched),
                None => (HashSet::new(), BTreeSet::new()),
            };
            for name in &watched {
                if decided.contains(name) {
                    continue;
                }
                // The name is unchanged, so the parent that holds it keeps the
                // lineage. A parent that does not hold it may still be searched
                // further back — but only when no other parent edge explained
                // the name, so a merge cannot drag in an older, unrelated file
                // from the side that never had it.
                if holds_file(&edge.tree, name) || !mentioned.contains(name) {
                    inherited.insert(name.clone());
                }
            }
            if !inherited.is_empty() {
                watch.entry(edge.oid).or_default().extend(inherited);
            }
        }

        // A root commit has no parent to compare with; Git's empty tree is its
        // baseline. The file can only have been added there.
        if parent_ids.is_empty() && passed_cursor && !is_cursor && holds_any(&tree, &watched) {
            let diff = diff_against(&repository, None, &tree).map_err(|error| {
                Problem::new(format!(
                    "Commit {id}'s changes to the followed file could not be compared: {error}"
                ))
            })?;
            let changes = changes_in(&diff, &watched);
            if !changes.is_empty() {
                if entries.len() == limit {
                    truncated = true;
                } else {
                    entries.push(entry_of(&commit, &id, changes));
                }
            }
        }
        if truncated {
            break;
        }
    }

    if !cursor_seen {
        return Err(Problem::new(
            "The file's history changed since this page was read; reopen the repository to continue.",
        ));
    }
    Ok(FileHistoryPage {
        entries,
        truncated,
        limit,
    })
}

/// One commit's row for the followed file.
fn entry_of(
    commit: &git2::Commit<'_>,
    id: &str,
    changes: Vec<FileHistoryChange>,
) -> FileHistoryEntry {
    let author = commit.author();
    let when = author.when();
    FileHistoryEntry {
        oid: id.to_owned(),
        short_oid: short(id),
        subject: subject_of(commit),
        author: author.name().unwrap_or("unknown author").to_owned(),
        authored_at: format_timestamp(when.seconds(), when.offset_minutes()),
        changes,
    }
}

/// Every transition in `diff` that touches one of the watched names.
fn changes_in(diff: &git2::Diff<'_>, watched: &BTreeSet<Vec<u8>>) -> Vec<FileHistoryChange> {
    let mut changes = Vec::new();
    for delta in diff.deltas() {
        if matches!(delta.status(), git2::Delta::Unmodified) {
            continue;
        }
        let touches = delta
            .old_file()
            .path()
            .is_some_and(|path| watched.contains(path.as_os_str().as_bytes()))
            || delta
                .new_file()
                .path()
                .is_some_and(|path| watched.contains(path.as_os_str().as_bytes()));
        if touches {
            changes.push(change_of(&delta));
        }
    }
    changes
}

/// One delta as a followed-file transition.
///
/// The path pair and file identity are exactly what [`crate::read_commit`]
/// derives, so the identity selects this file in that commit's comparison.
fn change_of(delta: &git2::DiffDelta<'_>) -> FileHistoryChange {
    let old = delta.old_file();
    let new = delta.new_file();
    let added = matches!(delta.status(), git2::Delta::Added);
    let deleted = matches!(delta.status(), git2::Delta::Deleted);
    let path = new
        .path()
        .or_else(|| old.path())
        .expect("a changed file always has a path");
    let kind = match delta.status() {
        git2::Delta::Added => FileHistoryChangeKind::Added,
        git2::Delta::Deleted => FileHistoryChangeKind::Deleted,
        git2::Delta::Renamed => FileHistoryChangeKind::Renamed,
        _ if old.mode() != new.mode() && old.id() == new.id() => FileHistoryChangeKind::ModeChanged,
        _ => FileHistoryChangeKind::Modified,
    };
    let previous = match delta.status() {
        git2::Delta::Renamed => old
            .path()
            .map(|path| FileHistoryPath::from_raw(path.as_os_str().as_bytes().to_vec())),
        _ => None,
    };
    FileHistoryChange {
        kind,
        previous,
        path: FileHistoryPath::from_raw(path.as_os_str().as_bytes().to_vec()),
        file: file_id(
            (!added).then(|| old.path()).flatten(),
            (!deleted).then(|| new.path()).flatten(),
        ),
    }
}

/// One parent edge of a commit, with the diff against it when the followed
/// name exists on either side.
struct ParentEdge<'repo> {
    oid: git2::Oid,
    tree: git2::Tree<'repo>,
    diff: Option<git2::Diff<'repo>>,
}

/// The watched names one edge's diff decides, and the older names they had.
///
/// Walking backwards, a rename maps the newer name to its older source, and an
/// addition stops the lineage: a path this commit created is not continued into
/// an older file that merely shared its name.
fn inherited_from_diff(
    diff: &git2::Diff<'_>,
    watched: &BTreeSet<Vec<u8>>,
) -> (HashSet<Vec<u8>>, BTreeSet<Vec<u8>>) {
    let mut decided = HashSet::new();
    let mut inherited = BTreeSet::new();
    for delta in diff.deltas() {
        let old = delta.old_file();
        let new = delta.new_file();
        if let Some(new_path) = new.path() {
            let raw = new_path.as_os_str().as_bytes();
            if watched.contains(raw) {
                decided.insert(raw.to_vec());
                // A copy is a new file too: its source is a different file even
                // though it shares content.
                if !matches!(delta.status(), git2::Delta::Added | git2::Delta::Copied)
                    && let Some(old_path) = old.path()
                {
                    inherited.insert(old_path.as_os_str().as_bytes().to_vec());
                }
            }
        }
        if let Some(old_path) = old.path() {
            let raw = old_path.as_os_str().as_bytes();
            if watched.contains(raw) {
                decided.insert(raw.to_vec());
                // The commit deleted this name or renamed it away; the parent
                // is where the file still had it.
                if new.path() != Some(old_path) {
                    inherited.insert(raw.to_vec());
                }
            }
        }
    }
    (decided, inherited)
}

/// Whether `tree` holds a file (a blob, a symlink blob, or a submodule) at the
/// raw path.
fn holds_file(tree: &git2::Tree<'_>, raw: &[u8]) -> bool {
    let path = Path::new(OsStr::from_bytes(raw));
    matches!(
        tree.get_path(path).map(|entry| entry.kind()),
        Ok(Some(git2::ObjectType::Blob)) | Ok(Some(git2::ObjectType::Commit))
    )
}

/// Whether `tree` holds a file at any of the watched names.
fn holds_any(tree: &git2::Tree<'_>, watched: &BTreeSet<Vec<u8>>) -> bool {
    watched.iter().any(|raw| holds_file(tree, raw))
}
