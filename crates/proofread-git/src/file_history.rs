use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use proofread_comparison::{ComparisonId, FileId};

use crate::Problem;
use crate::commit::{diff_against, display_path, file_id};
use crate::commit_comparison_id;
use crate::history::{read_ref_tips, subject_of};
use crate::open::{open_repository, short};
use crate::raw_path::path_of;
use crate::time::format_timestamp;

pub const FILE_HISTORY_LIMIT: usize = 100;

pub const MAX_FILE_HISTORY_LIMIT: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileHistoryPath {
    raw: Vec<u8>,
    display: String,
}

impl FileHistoryPath {
    pub fn from_raw(raw: impl Into<Vec<u8>>) -> Self {
        let raw = raw.into();
        let display = display_path(&path_of(&raw));
        Self { raw, display }
    }

    pub fn from_display(display: &str) -> Option<Self> {
        raw_from_display(display).map(Self::from_raw)
    }

    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The path as this device names it, under the checkout.
    pub fn to_path(&self) -> PathBuf {
        path_of(&self.raw).into_owned()
    }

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum FileHistoryChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    ModeChanged,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileHistoryChange {
    kind: FileHistoryChangeKind,
    previous: Option<FileHistoryPath>,
    path: FileHistoryPath,
    file: FileId,
}

impl FileHistoryChange {
    pub fn kind(&self) -> FileHistoryChangeKind {
        self.kind
    }

    pub fn path(&self) -> &FileHistoryPath {
        &self.path
    }

    pub fn previous_path(&self) -> Option<&FileHistoryPath> {
        self.previous.as_ref()
    }

    pub fn file(&self) -> &FileId {
        &self.file
    }
}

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

    pub fn comparison_id(&self) -> ComparisonId {
        commit_comparison_id(&self.oid)
    }

    pub fn changes(&self) -> &[FileHistoryChange] {
        &self.changes
    }

    pub fn path(&self) -> &FileHistoryPath {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .path()
    }

    pub fn previous_path(&self) -> Option<&FileHistoryPath> {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .previous_path()
    }

    pub fn change(&self) -> FileHistoryChangeKind {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .kind()
    }

    pub fn file(&self) -> &FileId {
        self.changes
            .first()
            .expect("a file-history entry always has a change")
            .file()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileHistoryPage {
    entries: Vec<FileHistoryEntry>,
    truncated: bool,
    limit: usize,
}

impl FileHistoryPage {
    pub fn entries(&self) -> &[FileHistoryEntry] {
        &self.entries
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub fn read_file_history(
    repository: impl AsRef<Path>,
    file: &FileHistoryPath,
    limit: usize,
) -> Result<FileHistoryPage, Problem> {
    read_file_history_after(repository, file, None, limit)
}

pub fn read_file_history_after(
    repository: impl AsRef<Path>,
    file: &FileHistoryPath,
    after: Option<&str>,
    limit: usize,
) -> Result<FileHistoryPage, Problem> {
    let repository = open_repository(repository.as_ref())?;
    let limit = limit.clamp(1, MAX_FILE_HISTORY_LIMIT);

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
                        let raw = path.as_os_str().as_encoded_bytes();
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

fn changes_in(diff: &git2::Diff<'_>, watched: &BTreeSet<Vec<u8>>) -> Vec<FileHistoryChange> {
    let mut changes = Vec::new();
    for delta in diff.deltas() {
        if matches!(delta.status(), git2::Delta::Unmodified) {
            continue;
        }
        let touches = delta
            .old_file()
            .path()
            .is_some_and(|path| watched.contains(path.as_os_str().as_encoded_bytes()))
            || delta
                .new_file()
                .path()
                .is_some_and(|path| watched.contains(path.as_os_str().as_encoded_bytes()));
        if touches {
            changes.push(change_of(&delta));
        }
    }
    changes
}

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
            .map(|path| FileHistoryPath::from_raw(path.as_os_str().as_encoded_bytes().to_vec())),
        _ => None,
    };
    FileHistoryChange {
        kind,
        previous,
        path: FileHistoryPath::from_raw(path.as_os_str().as_encoded_bytes().to_vec()),
        file: file_id(
            (!added).then(|| old.path()).flatten(),
            (!deleted).then(|| new.path()).flatten(),
        ),
    }
}

struct ParentEdge<'repo> {
    oid: git2::Oid,
    tree: git2::Tree<'repo>,
    diff: Option<git2::Diff<'repo>>,
}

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
            let raw = new_path.as_os_str().as_encoded_bytes();
            if watched.contains(raw) {
                decided.insert(raw.to_vec());
                // A copy is a new file too: its source is a different file even
                // though it shares content.
                if !matches!(delta.status(), git2::Delta::Added | git2::Delta::Copied)
                    && let Some(old_path) = old.path()
                {
                    inherited.insert(old_path.as_os_str().as_encoded_bytes().to_vec());
                }
            }
        }
        if let Some(old_path) = old.path() {
            let raw = old_path.as_os_str().as_encoded_bytes();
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

fn holds_file(tree: &git2::Tree<'_>, raw: &[u8]) -> bool {
    matches!(
        tree.get_path(&path_of(raw)).map(|entry| entry.kind()),
        Ok(Some(git2::ObjectType::Blob)) | Ok(Some(git2::ObjectType::Commit))
    )
}

fn holds_any(tree: &git2::Tree<'_>, watched: &BTreeSet<Vec<u8>>) -> bool {
    watched.iter().any(|raw| holds_file(tree, raw))
}
