use std::path::Path;

use proofread_comparison::{
    ChangedFile, Comparison, ComparisonId, Content, FileId, FileSide, MAX_ARTIFACT_SIDE_BYTES,
    SideFacts, Snapshot, SnapshotId,
};

use crate::history::message_text;
use crate::open::{open_repository, short};
use crate::problem::Problem;
use crate::time::format_timestamp;
use crate::{MAX_TEXT_SIDE_BYTES, commit_comparison_id};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "CommitMetadataFields")]
pub struct CommitMetadata {
    id: String,
    short_id: String,
    author: String,
    authored_at: String,
    authored_seconds: i64,
    subject: String,
    body: String,
}

#[derive(serde::Deserialize)]
struct CommitMetadataFields {
    id: String,
    author: String,
    authored_at: String,
    authored_seconds: i64,
    subject: String,
    body: String,
}

impl From<CommitMetadataFields> for CommitMetadata {
    fn from(fields: CommitMetadataFields) -> Self {
        Self {
            short_id: short(&fields.id),
            id: fields.id,
            author: fields.author,
            authored_at: fields.authored_at,
            authored_seconds: fields.authored_seconds,
            subject: fields.subject,
            body: fields.body,
        }
    }
}

impl CommitMetadata {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn short_id(&self) -> &str {
        &self.short_id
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

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn body(&self) -> &str {
        &self.body
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "ComparisonParentFields")]
pub struct ComparisonParent {
    oid: String,
    short_oid: String,
    position: usize,
    count: usize,
}

#[derive(serde::Deserialize)]
struct ComparisonParentFields {
    oid: String,
    position: usize,
    count: usize,
}

impl From<ComparisonParentFields> for ComparisonParent {
    fn from(fields: ComparisonParentFields) -> Self {
        Self::new(fields.oid, fields.position, fields.count)
    }
}

impl ComparisonParent {
    fn new(oid: String, position: usize, count: usize) -> Self {
        Self {
            short_oid: short(&oid),
            oid,
            position,
            count,
        }
    }

    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn short_oid(&self) -> &str {
        &self.short_oid
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn parent_count(&self) -> usize {
        self.count
    }

    pub fn is_first(&self) -> bool {
        self.position == 1
    }

    pub fn label(&self) -> String {
        if self.count > 1 {
            format!("{} · {}", self.short_oid, ordinal_parent(self.position))
        } else {
            self.short_oid.clone()
        }
    }
}

fn ordinal_parent(position: usize) -> String {
    let word = match position {
        1 => "first",
        2 => "second",
        3 => "third",
        4 => "fourth",
        5 => "fifth",
        6 => "sixth",
        7 => "seventh",
        8 => "eighth",
        9 => "ninth",
        10 => "tenth",
        other => return format!("parent {other}"),
    };
    format!("{word} parent")
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ComparisonBase {
    FirstParent,
    Parent(ComparisonParent),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitDescription {
    commit: ComparisonId,
    metadata: CommitMetadata,
    parents: Vec<ComparisonParent>,
}

impl CommitDescription {
    pub fn metadata(&self) -> &CommitMetadata {
        &self.metadata
    }

    pub fn commit_comparison(&self) -> &ComparisonId {
        &self.commit
    }

    pub fn parents(&self) -> &[ComparisonParent] {
        &self.parents
    }

    pub fn first_parent(&self) -> Option<&ComparisonParent> {
        self.parents.first()
    }

    pub fn parent(&self, oid: &str) -> Option<&ComparisonParent> {
        self.parents.iter().find(|parent| parent.oid() == oid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitReview {
    description: CommitDescription,
    baseline: Option<ComparisonParent>,
    comparison: Comparison,
}

impl CommitReview {
    pub fn metadata(&self) -> &CommitMetadata {
        self.description.metadata()
    }

    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }

    #[must_use]
    pub fn with_comparison(mut self, comparison: Comparison) -> Self {
        self.comparison = comparison;
        self
    }

    pub fn description(&self) -> &CommitDescription {
        &self.description
    }

    pub fn commit_comparison(&self) -> &ComparisonId {
        self.description.commit_comparison()
    }

    pub fn parents(&self) -> &[ComparisonParent] {
        self.description.parents()
    }

    pub fn baseline(&self) -> Option<&ComparisonParent> {
        self.baseline.as_ref()
    }
}

pub fn describe_commit(path: impl AsRef<Path>, oid: &str) -> Result<CommitDescription, Problem> {
    let repository = open_repository(path.as_ref())?;
    let oid = git2::Oid::from_str(oid)
        .map_err(|error| Problem::new(format!("`{oid}` is not a commit id: {error}")))?;
    let commit = repository
        .find_commit(oid)
        .map_err(|error| Problem::new(format!("Commit {oid} could not be read: {error}")))?;
    Ok(description_of(&commit, oid))
}

pub fn read_commit(path: impl AsRef<Path>, oid: &str) -> Result<CommitReview, Problem> {
    read_commit_based(path, oid, &ComparisonBase::FirstParent)
}

pub fn read_commit_based(
    path: impl AsRef<Path>,
    oid: &str,
    base: &ComparisonBase,
) -> Result<CommitReview, Problem> {
    let repository = open_repository(path.as_ref())?;
    let oid = git2::Oid::from_str(oid)
        .map_err(|error| Problem::new(format!("`{oid}` is not a commit id: {error}")))?;
    let commit = repository
        .find_commit(oid)
        .map_err(|error| Problem::new(format!("Commit {oid} could not be read: {error}")))?;
    let tree = commit
        .tree()
        .map_err(|error| Problem::new(format!("Commit {oid}'s tree could not be read: {error}")))?;
    let description = description_of(&commit, oid);
    let baseline = choose_baseline(description.parents(), base, oid)?;

    let (baseline_tree, baseline_label) = match &baseline {
        // `None` is libgit2's empty tree. Building the empty tree object would
        // write to the object store, and reviewing must not mutate a repository.
        None => (None, "Empty tree".to_owned()),
        Some(parent) => {
            // Only the chosen parent is read. A parent the user did not choose
            // may be missing from a partial local cache, and that must not stop
            // any readable baseline from being compared.
            let parent_commit = commit.parent(parent.position() - 1).map_err(|error| {
                Problem::new(format!(
                    "Commit {oid}'s {} could not be read: {error}",
                    parent.label()
                ))
            })?;
            let parent_tree = parent_commit.tree().map_err(|error| {
                Problem::new(format!(
                    "Commit {oid}'s {} tree could not be read: {error}",
                    parent.label()
                ))
            })?;
            (Some(parent_tree), parent.label())
        }
    };

    let diff = diff_against(&repository, baseline_tree.as_ref(), &tree)
        .map_err(|error| Problem::new(format!("Commit {oid} could not be compared: {error}")))?;

    let files = changed_files(&repository, &diff)?;

    let comparison = Comparison::new(
        comparison_id(&oid.to_string(), &baseline),
        Snapshot::new(
            SnapshotId::new(match &baseline_tree {
                Some(tree) => format!("git/tree/{}", tree.id()),
                None => "git/empty-tree".to_owned(),
            }),
            baseline_label,
        ),
        Snapshot::new(
            SnapshotId::new(format!("git/tree/{}", tree.id())),
            short(&oid.to_string()),
        ),
        files,
    );

    Ok(CommitReview {
        description,
        baseline,
        comparison,
    })
}

pub(crate) fn changed_files(
    repository: &git2::Repository,
    diff: &git2::Diff<'_>,
) -> Result<Vec<ChangedFile>, Problem> {
    let mut files = Vec::new();
    for index in 0..diff.deltas().len() {
        let delta = diff
            .deltas()
            .nth(index)
            .ok_or_else(|| Problem::new("A changed file disappeared while it was being read."))?;
        let status = delta.status();
        // A file in conflict has no one entry in an index to compare.
        if matches!(status, git2::Delta::Unmodified | git2::Delta::Conflicted) {
            continue;
        }
        let old = delta.old_file();
        let new = delta.new_file();
        let path = new
            .path()
            .or_else(|| old.path())
            .map(display_path)
            .unwrap_or_else(|| "unknown path".to_owned());
        let added = matches!(status, git2::Delta::Added);
        let deleted = matches!(status, git2::Delta::Deleted);
        let original = if added {
            FileSide::Missing
        } else {
            FileSide::present_with(
                side_path(&old, &path),
                side_content(repository, &old),
                side_facts(&old),
            )
        };
        let modified = if deleted {
            FileSide::Missing
        } else {
            FileSide::present_with(
                side_path(&new, &path),
                side_content(repository, &new),
                side_facts(&new),
            )
        };
        let id = file_id(
            (!added).then(|| old.path()).flatten(),
            (!deleted).then(|| new.path()).flatten(),
        );
        files.push(ChangedFile::new(id, original, modified));
    }
    Ok(files)
}

fn description_of(commit: &git2::Commit<'_>, oid: git2::Oid) -> CommitDescription {
    CommitDescription {
        commit: commit_comparison_id(&oid.to_string()),
        metadata: metadata_of(commit, oid),
        parents: parent_descriptions(commit),
    }
}

/// The identities come from the commit's parent list, so this reads no parent
/// commit: a parent that is missing from the object store is still named here,
/// and only choosing it needs its objects.
fn parent_descriptions(commit: &git2::Commit<'_>) -> Vec<ComparisonParent> {
    let count = commit.parent_count();
    (0..count)
        .filter_map(|index| {
            commit
                .parent_id(index)
                .ok()
                .map(|oid| ComparisonParent::new(oid.to_string(), index + 1, count))
        })
        .collect()
}

fn metadata_of(commit: &git2::Commit<'_>, oid: git2::Oid) -> CommitMetadata {
    let message = message_text(commit);
    let (subject, body) = match message.split_once('\n') {
        Some((subject, rest)) => (
            subject.to_owned(),
            rest.strip_prefix('\n')
                .unwrap_or(rest)
                .trim_end()
                .to_owned(),
        ),
        None => (message.trim_end().to_owned(), String::new()),
    };
    let message_subject = commit
        .summary()
        .ok()
        .flatten()
        .map(str::to_owned)
        .unwrap_or(subject);
    let author = commit.author();
    let when = author.when();
    CommitMetadata {
        id: oid.to_string(),
        short_id: short(&oid.to_string()),
        author: author.name().unwrap_or("unknown author").to_owned(),
        authored_at: format_timestamp(when.seconds(), when.offset_minutes()),
        authored_seconds: when.seconds(),
        subject: message_subject,
        body,
    }
}

fn choose_baseline(
    parents: &[ComparisonParent],
    base: &ComparisonBase,
    oid: git2::Oid,
) -> Result<Option<ComparisonParent>, Problem> {
    match base {
        ComparisonBase::FirstParent => Ok(parents.first().cloned()),
        ComparisonBase::Parent(chosen) => {
            if parents.is_empty() {
                return Err(Problem::new(format!(
                    "Commit {oid} is a root commit, so it has no parent to compare with."
                )));
            }
            parents
                .iter()
                .find(|parent| parent.oid() == chosen.oid())
                .cloned()
                .map(Some)
                .ok_or_else(|| {
                    Problem::new(format!(
                        "{} is not a parent of commit {oid}.",
                        short(chosen.oid())
                    ))
                })
        }
    }
}

fn comparison_id(oid: &str, baseline: &Option<ComparisonParent>) -> ComparisonId {
    match baseline {
        Some(parent) if !parent.is_first() => {
            ComparisonId::new(format!("git/{oid}/parent/{}", parent.oid()))
        }
        _ => commit_comparison_id(oid),
    }
}

pub(crate) fn diff_against<'repo>(
    repository: &'repo git2::Repository,
    baseline: Option<&git2::Tree<'_>>,
    tree: &git2::Tree<'_>,
) -> Result<git2::Diff<'repo>, git2::Error> {
    let mut options = git2::DiffOptions::new();
    options.max_size(MAX_TEXT_SIDE_BYTES as i64);
    options.context_lines(3);
    options.include_typechange(true);
    let mut diff = repository.diff_tree_to_tree(baseline, Some(tree), Some(&mut options))?;
    find_renames(repository, &mut diff)?;
    Ok(diff)
}

/// Rename detection is the one place libgit2 reads blobs the diff's read cap
/// does not bound: it loads every added and deleted candidate whose sizes are
/// within a factor of eight (libgit2 1.9.7 `diff_tform.c`,
/// `similarity_sig`/`similarity_measure`), ignoring `max_size` and the binary
/// flag.
pub(crate) fn find_renames(
    repository: &git2::Repository,
    diff: &mut git2::Diff<'_>,
) -> Result<(), git2::Error> {
    let mut find = git2::DiffFindOptions::new();
    find.renames(true);
    if !similarity_candidates_are_bounded(repository, diff) {
        find.exact_match_only(true);
    }
    diff.find_similar(Some(&mut find))
}

const MAX_RENAME_SIMILARITY_SIDE_BYTES: usize = MAX_TEXT_SIDE_BYTES;

fn similarity_candidates_are_bounded(repository: &git2::Repository, diff: &git2::Diff<'_>) -> bool {
    let Ok(odb) = repository.odb() else {
        return false;
    };
    for delta in diff.deltas() {
        let side = match delta.status() {
            git2::Delta::Added => delta.new_file(),
            git2::Delta::Deleted => delta.old_file(),
            // Similarity only considers added and deleted plain blobs (copies
            // from unmodified and rewrite splitting are not requested).
            _ => continue,
        };
        match odb.read_header(side.id()) {
            Ok((size, _)) if (size as u64) <= MAX_RENAME_SIMILARITY_SIDE_BYTES as u64 => {}
            _ => return false,
        }
    }
    true
}

pub(crate) fn file_id(original: Option<&Path>, modified: Option<&Path>) -> FileId {
    let mut framed = Vec::with_capacity(64);
    for side in [original, modified] {
        match side {
            Some(path) => {
                let bytes = path.as_os_str().as_encoded_bytes();
                framed.push(1);
                framed.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                framed.extend_from_slice(bytes);
            }
            None => framed.push(0),
        }
    }
    let oid = git2::Oid::hash_object(git2::ObjectType::Blob, &framed)
        .expect("hashing a path pair in memory cannot fail");
    FileId::new(format!("git/file/{oid}"))
}

pub(crate) fn side_path(file: &git2::DiffFile<'_>, fallback: &str) -> String {
    file.path()
        .map(display_path)
        .unwrap_or_else(|| fallback.to_owned())
}

/// Every emitted `\` introduces exactly one escape, which makes the
/// conversion injective: distinct byte paths always produce distinct display
/// paths.
pub(crate) fn display_path(path: &Path) -> String {
    display_bytes(path.as_os_str().as_encoded_bytes())
}

/// As [`display_path`], of the bytes Git holds: no system has to be able to
/// name them as a path.
pub(crate) fn display_bytes(bytes: &[u8]) -> String {
    let mut display = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                push_visible(&mut display, text);
                return display;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    let text = std::str::from_utf8(&rest[..valid])
                        .expect("a prefix from_utf8 already accepted");
                    push_visible(&mut display, text);
                }
                let invalid = error.error_len().unwrap_or(rest.len() - valid);
                for byte in &rest[valid..valid + invalid] {
                    push_escape(&mut display, *byte);
                }
                rest = &rest[valid + invalid..];
            }
        }
    }
}

fn push_visible(display: &mut String, text: &str) {
    for character in text.chars() {
        match character {
            '\\' => display.push_str("\\\\"),
            '"' => display.push_str("\\\""),
            control if control.is_control() => {
                let mut buffer = [0u8; 4];
                for byte in control.encode_utf8(&mut buffer).as_bytes() {
                    push_escape(display, *byte);
                }
            }
            other => display.push(other),
        }
    }
}

fn push_escape(display: &mut String, byte: u8) {
    display.push_str(&format!("\\{byte:03o}"));
}

pub(crate) fn side_facts(file: &git2::DiffFile<'_>) -> SideFacts {
    SideFacts::new()
        .with_identity(file.id().to_string())
        .with_mode(mode_text(file.mode()))
}

pub(crate) fn mode_text(mode: git2::FileMode) -> String {
    format!("{:06o}", i32::from(mode))
}

pub(crate) fn side_content(repository: &git2::Repository, file: &git2::DiffFile<'_>) -> Content {
    if matches!(file.mode(), git2::FileMode::Commit) {
        return submodule_content();
    }
    blob_content(repository, file.id())
}

pub fn read_side_content(
    path: impl AsRef<Path>,
    id: &str,
    mode: Option<&str>,
) -> Result<Content, Problem> {
    let repository = open_repository(path.as_ref())?;
    if mode == Some(mode_text(git2::FileMode::Commit).as_str()) {
        return Ok(submodule_content());
    }
    let oid = git2::Oid::from_str(id)
        .map_err(|error| Problem::new(format!("`{id}` is not an object id: {error}")))?;
    Ok(blob_content(&repository, oid))
}

/// Where one side of a file is, to be read whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WholeSide {
    /// The id of the object that holds it.
    Object(String),
    /// The file as it is on disk now, by its path in the repository.
    OnDisk(String),
}

/// All of a side, for what a comparison leaves unloaded because it is no text
/// to be compared line by line. Larger than `most` is a problem.
pub fn read_whole_side(
    path: impl AsRef<Path>,
    side: &WholeSide,
    most: usize,
) -> Result<Vec<u8>, Problem> {
    let repository = open_repository(path.as_ref())?;
    let too_large =
        |size: u64| Problem::new(format!("It is {size} bytes; {most} at most are read."));
    match side {
        WholeSide::Object(id) => {
            let oid = git2::Oid::from_str(id)
                .map_err(|error| Problem::new(format!("`{id}` is not an object id: {error}")))?;
            let failed = |error: git2::Error| {
                Problem::new(format!("It could not be read from the repository: {error}"))
            };
            let (size, _) = repository
                .odb()
                .and_then(|odb| odb.read_header(oid))
                .map_err(failed)?;
            if size > most {
                return Err(too_large(size as u64));
            }
            let blob = repository.find_blob(oid).map_err(failed)?;
            Ok(blob.content().to_vec())
        }
        WholeSide::OnDisk(file) => {
            use std::io::Read as _;
            let failed =
                |error: std::io::Error| Problem::new(format!("It could not be read: {error}"));
            let full = repository
                .workdir()
                .ok_or_else(|| Problem::new("The repository has no files on disk."))?
                .join(file);
            // Not a link, a device or a pipe, which could be read without end.
            let found = std::fs::symlink_metadata(&full).map_err(failed)?;
            if !found.is_file() {
                return Err(Problem::new("It is not a file."));
            }
            let mut bytes = Vec::new();
            std::fs::File::open(&full)
                .map_err(failed)?
                .take(most as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(failed)?;
            if bytes.len() > most {
                return Err(too_large(found.len()));
            }
            Ok(bytes)
        }
    }
}

/// The bound is checked against the object header, which is authoritative and
/// reads no content: a delta's own size can still be zero before its content is
/// materialized, so trusting it would let a large blob be loaded in full.
pub(crate) fn blob_content(repository: &git2::Repository, oid: git2::Oid) -> Content {
    let Ok(odb) = repository.odb() else {
        return unreadable_object();
    };
    let Ok((size, _kind)) = odb.read_header(oid) else {
        return unreadable_object();
    };
    let size = size as u64;
    if size > MAX_TEXT_SIDE_BYTES as u64 {
        return too_large(size);
    }
    let Ok(blob) = repository.find_blob(oid) else {
        return unreadable_object();
    };
    let loaded = blob.size() as u64;
    if loaded > MAX_TEXT_SIDE_BYTES as u64 {
        return too_large(loaded);
    }
    bytes_content(blob.content(), blob.is_binary())
}

pub(crate) fn bytes_content(bytes: &[u8], binary: bool) -> Content {
    let loaded = bytes.len() as u64;
    if binary {
        return bounded_artifact(loaded, bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Content::text(text),
        Err(_) => bounded_artifact(loaded, bytes),
    }
}

fn bounded_artifact(loaded: u64, bytes: &[u8]) -> Content {
    if loaded <= MAX_ARTIFACT_SIDE_BYTES as u64 {
        return Content::artifact(OPAQUE_MEDIA, OPAQUE_SCHEMA, bytes);
    }
    Content::unloaded(OPAQUE_MEDIA, OPAQUE_SCHEMA, loaded)
}

pub(crate) fn too_large(size: u64) -> Content {
    Content::unloaded(OPAQUE_MEDIA, OPAQUE_SCHEMA, size)
}

pub(crate) fn submodule_content() -> Content {
    Content::unloaded_unknown_size(SUBMODULE_MEDIA, SUBMODULE_SCHEMA)
}

const OPAQUE_MEDIA: &str = "application/octet-stream";

const OPAQUE_SCHEMA: &str = "git/blob";

const SUBMODULE_MEDIA: &str = "application/vnd.git.submodule";

const SUBMODULE_SCHEMA: &str = "git/submodule";

pub(crate) fn unreadable_object() -> Content {
    Content::unloaded_unknown_size(OPAQUE_MEDIA, "git/blob/unreadable")
}
