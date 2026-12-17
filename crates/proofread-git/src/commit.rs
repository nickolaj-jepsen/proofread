//! One commit as a review: its metadata and its common-model comparison.
//!
//! A commit is not a patch format. The adapter compares the commit's tree with
//! an explicit baseline tree and reads both sides of every changed file, so the
//! review model, the built-in text tool, and any specialized tool all see the
//! same explicit snapshot pair — a root commit against the empty tree, a merge
//! against its first parent.

use std::os::unix::ffi::OsStrExt as _;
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

/// What the workspace shows above a commit's changes.
///
/// The fields mirror the sample review's metadata, so one detail band presents
/// either source.
///
/// Its abbreviated id is derived again from the full one when it is read.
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

/// A [`CommitMetadata`]'s fields as they are read.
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
    /// The whole commit identity.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The abbreviated commit identity.
    pub fn short_id(&self) -> &str {
        &self.short_id
    }

    /// Who authored the commit.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// When the commit was authored, in its own timezone.
    pub fn authored_at(&self) -> &str {
        &self.authored_at
    }

    /// When the commit was authored, in seconds since the Unix epoch, for
    /// reading its age.
    pub fn authored_seconds(&self) -> i64 {
        self.authored_seconds
    }

    /// The commit's first message line.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The rest of the commit message.
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// One parent of a commit, as the workspace can choose between the others.
///
/// The parent's own commit identity is what names it: its position exists only
/// to say "second parent" to a reader, so a reordering of a commit's parents
/// cannot make two choices share an identity. Only a commit the adapter read
/// produces one, which is why a choice cannot name a commit that is not a
/// parent at all.
/// Its serialized form names the oid, position and count; the abbreviated id
/// is derived again when it is read.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "ComparisonParentFields")]
pub struct ComparisonParent {
    oid: String,
    short_oid: String,
    position: usize,
    count: usize,
}

/// A [`ComparisonParent`]'s fields as they are read.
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

    /// The parent commit's full identity.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// The parent's abbreviated identity, as Git displays it.
    pub fn short_oid(&self) -> &str {
        &self.short_oid
    }

    /// The parent's 1-based position in the commit's own parent order.
    pub fn position(&self) -> usize {
        self.position
    }

    /// How many parents the commit has, so a reader can place this one.
    pub fn parent_count(&self) -> usize {
        self.count
    }

    /// Whether this is the commit's first parent, which is its default baseline.
    pub fn is_first(&self) -> bool {
        self.position == 1
    }

    /// The label naming this parent as one side of a comparison.
    ///
    /// A merge's parents are numbered; a normal commit's single parent is
    /// simply named, because there is nothing to choose between.
    pub fn label(&self) -> String {
        if self.count > 1 {
            format!("{} · {}", self.short_oid, ordinal_parent(self.position))
        } else {
            self.short_oid.clone()
        }
    }
}

/// "first parent", "second parent", … for the parents a merge can have.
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

/// Which baseline a commit's changes are compared with.
///
/// A root commit has no parent and is compared with Git's empty tree either
/// way; naming a parent for it is refused rather than silently ignored.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ComparisonBase {
    /// The commit's own first parent: the baseline a commit review starts from.
    FirstParent,
    /// One parent the commit has, chosen explicitly.
    Parent(ComparisonParent),
}

/// One commit's own facts: its metadata and the parents it has.
///
/// A commit is described without comparing it with anything, so the workspace
/// can name the commit and offer the parents it really has even when the chosen
/// baseline cannot be read. The parents come from the commit's own parent list,
/// so describing a merge never requires the parent commits' objects.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitDescription {
    commit: ComparisonId,
    metadata: CommitMetadata,
    parents: Vec<ComparisonParent>,
}

impl CommitDescription {
    /// The commit's metadata and message.
    pub fn metadata(&self) -> &CommitMetadata {
        &self.metadata
    }

    /// The commit's own comparison identity: this commit against its first
    /// parent, or against the empty tree when it is a root commit.
    ///
    /// It is the identity the workspace's history row carries, so it stays the
    /// same whichever parent the user chose to look through.
    pub fn commit_comparison(&self) -> &ComparisonId {
        &self.commit
    }

    /// Every parent the commit has, in Git's own order.
    pub fn parents(&self) -> &[ComparisonParent] {
        &self.parents
    }

    /// The parent a commit starts from: the first one, or `None` for a root
    /// commit, whose baseline is the empty tree.
    pub fn first_parent(&self) -> Option<&ComparisonParent> {
        self.parents.first()
    }

    /// One of this commit's parents by its own identity.
    pub fn parent(&self, oid: &str) -> Option<&ComparisonParent> {
        self.parents.iter().find(|parent| parent.oid() == oid)
    }
}

/// One commit's description and its explicit original/modified comparison.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitReview {
    description: CommitDescription,
    baseline: Option<ComparisonParent>,
    comparison: Comparison,
}

impl CommitReview {
    /// The commit's metadata and message.
    pub fn metadata(&self) -> &CommitMetadata {
        self.description.metadata()
    }

    /// The comparison the commit is reviewed with.
    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }

    /// The same review reading `comparison` instead, as when a carrier leaves
    /// some of its content unloaded.
    #[must_use]
    pub fn with_comparison(mut self, comparison: Comparison) -> Self {
        self.comparison = comparison;
        self
    }

    /// The commit's own facts: metadata and the parents it has.
    pub fn description(&self) -> &CommitDescription {
        &self.description
    }

    /// The commit's own comparison identity.
    ///
    /// It is the identity the workspace's history row carries, so it stays the
    /// same whichever parent the user chose to look through.
    pub fn commit_comparison(&self) -> &ComparisonId {
        self.description.commit_comparison()
    }

    /// Every parent the commit has, in Git's own order.
    pub fn parents(&self) -> &[ComparisonParent] {
        self.description.parents()
    }

    /// The parent this review compares against.
    ///
    /// `None` only for a root commit, whose baseline is the empty tree.
    pub fn baseline(&self) -> Option<&ComparisonParent> {
        self.baseline.as_ref()
    }
}

/// Describe one commit: its metadata and the parents it has, without comparing
/// it with any of them.
///
/// This is what lets a workspace name a commit and offer its real parents when
/// the selected baseline cannot be read: only the commit itself is read, and
/// the parent identities come from the commit's own parent list rather than
/// from loading every parent commit.
pub fn describe_commit(path: impl AsRef<Path>, oid: &str) -> Result<CommitDescription, Problem> {
    let repository = open_repository(path.as_ref())?;
    let oid = git2::Oid::from_str(oid)
        .map_err(|error| Problem::new(format!("`{oid}` is not a commit id: {error}")))?;
    let commit = repository
        .find_commit(oid)
        .map_err(|error| Problem::new(format!("Commit {oid} could not be read: {error}")))?;
    Ok(description_of(&commit, oid))
}

/// Read one commit as a review of its changes.
///
/// An ordinary commit is compared with its sole parent; a root commit with
/// Git's empty tree, which is passed as libgit2's null tree so reviewing it
/// never writes an object; a merge with its first parent, labelled as such
/// until another parent is chosen with [`read_commit_based`].
pub fn read_commit(path: impl AsRef<Path>, oid: &str) -> Result<CommitReview, Problem> {
    read_commit_based(path, oid, &ComparisonBase::FirstParent)
}

/// Read one commit against an explicitly chosen baseline.
///
/// This is the same read as [`read_commit`] with the baseline named: the same
/// diff, the same file sides, and the same comparison the workspace already
/// presents. Choosing a merge's first parent is the commit's own comparison;
/// another parent is a distinct comparison identity whose original snapshot is
/// that parent's tree.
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

/// Every changed file of one diff, with both sides read.
///
/// This is the adapter's only diff-to-files policy, shared by the commit
/// review and the branch comparison so both describe a change — an added,
/// deleted, renamed, or mode-only file — with the same sides and identities.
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

/// One commit's metadata and parents, from the commit object alone.
fn description_of(commit: &git2::Commit<'_>, oid: git2::Oid) -> CommitDescription {
    CommitDescription {
        commit: commit_comparison_id(&oid.to_string()),
        metadata: metadata_of(commit, oid),
        parents: parent_descriptions(commit),
    }
}

/// Every parent of `commit`, in Git's own order.
///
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

/// The message and attribution the detail band shows.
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

/// The parent one review compares against, from the choice the caller named.
///
/// A choice is resolved against the commit's real parents: the parent's own
/// identity decides, so a choice that names a commit this commit does not have
/// as a parent is refused instead of quietly comparing against another one.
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

/// The comparison identity of `oid` against one baseline.
///
/// The first parent is the commit's own comparison: choosing it explicitly
/// must not create a second identity for the same content. Another parent is
/// named after itself, so two baselines of one commit can never be confused.
fn comparison_id(oid: &str, baseline: &Option<ComparisonParent>) -> ComparisonId {
    match baseline {
        Some(parent) if !parent.is_first() => {
            ComparisonId::new(format!("git/{oid}/parent/{}", parent.oid()))
        }
        _ => commit_comparison_id(oid),
    }
}

/// One bounded, rename-aware diff between an optional baseline tree and a
/// commit's tree.
///
/// This is the adapter's only tree-diff policy, shared by the commit review
/// and the file-history query so both report the same paths, rename pairs, and
/// therefore the same [`FileId`].
///
/// - `max_size` bounds the patch content libgit2 generates.
/// - `include_typechange` keeps a file replaced by a symlink (or the reverse)
///   as one change rather than an unrelated delete and add.
///
/// Rename detection is the one place libgit2 reads blobs the diff's read cap
/// does not bound: it loads every added and deleted candidate whose sizes are
/// within a factor of eight (libgit2 1.9.7 `diff_tform.c`,
/// `similarity_sig`/`similarity_measure`), ignoring `max_size` and the binary
/// flag. Only a similarity pass whose candidates are all within the bound this
/// adapter reads anyway may load them; otherwise libgit2 is asked for exact
/// object-id matches, which it answers before computing a signature.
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

/// Pair the renames of one diff between stored blobs, within the bound
/// [`diff_against`] states.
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

/// The largest added or deleted side whose content libgit2 may read while
/// looking for renames.
///
/// It is the same bound the adapter reads content at anyway, so a similarity
/// pass can never load a side the review itself would have described instead.
const MAX_RENAME_SIMILARITY_SIDE_BYTES: usize = MAX_TEXT_SIDE_BYTES;

/// Whether every added and deleted side a similarity pass would read is within
/// [`MAX_RENAME_SIMILARITY_SIDE_BYTES`].
///
/// The size comes from the object header, which is authoritative and reads no
/// content. A candidate whose header cannot be read is treated as unbounded:
/// the adapter then asks for exact matches only rather than risk loading
/// content it cannot measure.
///
/// This is one pass over the diff's own iterator — no indexing, no repeated
/// `nth` over the FFI delta list — so every candidate is seen exactly once and
/// the cost stays linear in the number of changed files.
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

/// The stable identity of one changed file inside its comparison.
///
/// It is derived from the *raw* paths the file had and from which of those
/// sides exist — never from a list position and never from a display string: a
/// deleted path is not the file that was renamed onto that path, so display
/// text cannot be the identity. The framed bytes are hashed with Git's own
/// object hashing, which is in memory and writes no object: the identity is
/// compact, stable across reordering, and collision-resistant.
pub(crate) fn file_id(original: Option<&Path>, modified: Option<&Path>) -> FileId {
    let mut framed = Vec::with_capacity(64);
    for side in [original, modified] {
        match side {
            Some(path) => {
                let bytes = path.as_os_str().as_bytes();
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

/// The path this side had, in the same escaped display form as the row's path.
pub(crate) fn side_path(file: &git2::DiffFile<'_>, fallback: &str) -> String {
    file.path()
        .map(display_path)
        .unwrap_or_else(|| fallback.to_owned())
}

/// A lossless, readable display form of one raw Git path.
///
/// Git paths are bytes, and the review model speaks text, so the conversion has
/// to be reversible or two different paths can render the same and a real
/// rename looks like an unchanged file. This is the C-style escape Git itself
/// uses for unusual paths, applied per byte:
///
/// - a printable character of valid UTF-8 stays literal, so ordinary paths are
///   unchanged and non-ASCII names stay readable;
/// - `\` becomes `\\` and `"` becomes `\"`, so a path that merely *looks*
///   like an escape sequence cannot be confused with one;
/// - a control byte or a byte that is not part of valid UTF-8 becomes `\NNN`
///   (three octal digits).
///
/// Every emitted `\` therefore introduces exactly one escape, which makes the
/// conversion injective: distinct byte paths always produce distinct display
/// paths. The identity of a file is still derived from the raw bytes, not from
/// this string.
pub(crate) fn display_path(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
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

/// Appends valid text, escaping only what could be confused with an escape.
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

/// Appends one byte as a three-digit octal escape.
fn push_escape(display: &mut String, byte: u8) {
    display.push_str(&format!("\\{byte:03o}"));
}

/// What the tree declares about one side besides its content: the object id it
/// holds and the file mode it is stored with.
///
/// These are the facts a presentation needs to describe a change Git records
/// without a textual hunk — a pure rename, a mode-only change, a submodule
/// pointer — instead of drawing an empty diff. They stay opaque tokens outside
/// this crate: the review model and the built-in tool only display them.
pub(crate) fn side_facts(file: &git2::DiffFile<'_>) -> SideFacts {
    SideFacts::new()
        .with_identity(file.id().to_string())
        .with_mode(mode_text(file.mode()))
}

/// A Git file mode as the octal text a patch header uses (`100644`, `100755`,
/// `120000`, `160000`).
pub(crate) fn mode_text(mode: git2::FileMode) -> String {
    format!("{:06o}", i32::from(mode))
}

/// One side's approved content: text when it is UTF-8 within the read cap, and
/// an honest description of the content otherwise.
///
/// The bound is checked against the object header, which is authoritative and
/// reads no content: a delta's own size can still be zero before its content is
/// materialized, so trusting it would let a large blob be loaded in full. The
/// loaded blob's size is checked once more afterwards.
///
/// A small binary blob is carried as [`Content::Artifact`]: its exact bytes
/// with the one generic, source-neutral media type this adapter declares. The
/// adapter never guesses what the bytes mean — a specialized tool declares that
/// it accepts this source media and validates its own format. A larger binary,
/// a side over [`MAX_TEXT_SIDE_BYTES`], a submodule pointer, or an object that
/// cannot be read is never presented as an empty text change.
pub(crate) fn side_content(repository: &git2::Repository, file: &git2::DiffFile<'_>) -> Content {
    if matches!(file.mode(), git2::FileMode::Commit) {
        // A submodule entry is a pointer to a commit in another repository: it
        // has no blob here and no size this repository can report.
        return submodule_content();
    }
    blob_content(repository, file.id())
}

/// One side's content read by itself, from the object id and mode a review
/// stated for it ([`proofread_comparison::SideFacts`]), under the same bounds
/// and descriptions as the review's own read: a side a review left to be read
/// later is read without reading or diffing the review again.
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

/// The content of the blob `oid`, as [`side_content`] describes it.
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

/// Bytes within [`MAX_TEXT_SIDE_BYTES`] as content: text when they are UTF-8
/// and not `binary`, and opaque bytes otherwise.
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

/// A non-text blob as approved opaque bytes, or a description with its real
/// size when it is over [`MAX_ARTIFACT_SIDE_BYTES`] and therefore too large to
/// carry to a comparison tool.
fn bounded_artifact(loaded: u64, bytes: &[u8]) -> Content {
    if loaded <= MAX_ARTIFACT_SIDE_BYTES as u64 {
        return Content::artifact(OPAQUE_MEDIA, OPAQUE_SCHEMA, bytes);
    }
    Content::unloaded(OPAQUE_MEDIA, OPAQUE_SCHEMA, loaded)
}

/// A side over [`MAX_TEXT_SIDE_BYTES`], described by its size instead of loaded.
pub(crate) fn too_large(size: u64) -> Content {
    Content::unloaded(OPAQUE_MEDIA, OPAQUE_SCHEMA, size)
}

/// A pointer to a commit of another repository, which has no content here.
pub(crate) fn submodule_content() -> Content {
    Content::unloaded_unknown_size(SUBMODULE_MEDIA, SUBMODULE_SCHEMA)
}

/// The one generic media type this adapter declares for binary content.
///
/// It says only “opaque bytes”: the adapter does not parse, sniff, or name a
/// format, and a tool that wants to interpret them declares that it accepts
/// this source media and validates the format itself.
const OPAQUE_MEDIA: &str = "application/octet-stream";

/// The schema of an uninterpreted repository blob.
const OPAQUE_SCHEMA: &str = "git/blob";

/// The media type of a submodule pointer, which has no blob in this repository.
const SUBMODULE_MEDIA: &str = "application/vnd.git.submodule";

/// The schema of a submodule pointer.
const SUBMODULE_SCHEMA: &str = "git/submodule";

/// A side whose object exists but cannot be read.
///
/// No size is claimed: reporting “0 bytes” would describe an empty file, which
/// is a different fact from an object nobody could read.
pub(crate) fn unreadable_object() -> Content {
    Content::unloaded_unknown_size(OPAQUE_MEDIA, "git/blob/unreadable")
}
