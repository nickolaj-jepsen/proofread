//! One commit as a review: its metadata and its common-model comparison.
//!
//! A commit is not a patch format. The adapter compares the commit's tree with
//! an explicit baseline tree and reads both sides of every changed file, so the
//! review model, the built-in text tool, and any specialized tool all see the
//! same explicit snapshot pair — a root commit against the empty tree, a merge
//! against its first parent.

use std::path::Path;

use proofread_review::{ChangedFile, Comparison, Content, FileId, FileSide, Snapshot, SnapshotId};

use crate::history::message_text;
use crate::open::{open_repository, short};
use crate::problem::Problem;
use crate::time::format_timestamp;
use crate::{MAX_TEXT_SIDE_BYTES, commit_comparison_id};

/// What the workspace shows above a commit's changes.
///
/// The fields mirror the sample review's metadata, so one detail band presents
/// either source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitMetadata {
    short_id: String,
    author: String,
    authored_at: String,
    subject: String,
    body: String,
}

impl CommitMetadata {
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

    /// The commit's first message line.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The rest of the commit message.
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// One commit's metadata and its explicit original/modified comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitReview {
    metadata: CommitMetadata,
    comparison: Comparison,
}

impl CommitReview {
    /// The commit's metadata and message.
    pub fn metadata(&self) -> &CommitMetadata {
        &self.metadata
    }

    /// The comparison the commit is reviewed with.
    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }
}

/// Read one commit as a review of its changes.
///
/// An ordinary commit is compared with its sole parent; a root commit with
/// Git's empty tree, which is passed as libgit2's null tree so reviewing it
/// never writes an object; a merge with its first parent, labelled as such
/// until another parent can be chosen.
pub fn read_commit(path: impl AsRef<Path>, oid: &str) -> Result<CommitReview, Problem> {
    let repository = open_repository(path.as_ref())?;
    let oid = git2::Oid::from_str(oid)
        .map_err(|error| Problem::new(format!("`{oid}` is not a commit id: {error}")))?;
    let commit = repository
        .find_commit(oid)
        .map_err(|error| Problem::new(format!("Commit {oid} could not be read: {error}")))?;
    let tree = commit
        .tree()
        .map_err(|error| Problem::new(format!("Commit {oid}'s tree could not be read: {error}")))?;

    let (baseline, baseline_label) = if commit.parent_count() == 0 {
        // `None` is libgit2's empty tree. Building the empty tree object would
        // write to the object store, and reviewing must not mutate a repository.
        (None, "Empty tree".to_owned())
    } else {
        let parent = commit.parent(0).map_err(|error| {
            Problem::new(format!("Commit {oid}'s parent could not be read: {error}"))
        })?;
        let parent_tree = parent.tree().map_err(|error| {
            Problem::new(format!(
                "Commit {oid}'s parent tree could not be read: {error}"
            ))
        })?;
        let label = if commit.parent_count() > 1 {
            format!("{} · first parent", short(&parent.id().to_string()))
        } else {
            short(&parent.id().to_string())
        };
        (Some(parent_tree), label)
    };

    let mut options = git2::DiffOptions::new();
    // Bounded: a side over the read cap is reported as content the adapter did
    // not load, and libgit2 never materializes a larger blob for the diff.
    options.max_size(MAX_TEXT_SIDE_BYTES as i64);
    options.context_lines(3);
    options.include_typechange(true);
    let mut diff = repository
        .diff_tree_to_tree(baseline.as_ref(), Some(&tree), Some(&mut options))
        .map_err(|error| Problem::new(format!("Commit {oid} could not be compared: {error}")))?;
    let mut find = git2::DiffFindOptions::new();
    find.renames(true);
    diff.find_similar(Some(&mut find)).map_err(|error| {
        Problem::new(format!(
            "Commit {oid}'s renames could not be found: {error}"
        ))
    })?;

    let mut files = Vec::new();
    for index in 0..diff.deltas().len() {
        let delta = diff
            .deltas()
            .nth(index)
            .ok_or_else(|| Problem::new("A changed file disappeared while it was being read."))?;
        let status = delta.status();
        if matches!(status, git2::Delta::Unmodified) {
            continue;
        }
        let old = delta.old_file();
        let new = delta.new_file();
        let path = new
            .path()
            .or_else(|| old.path())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown path".to_owned());
        let original = if matches!(status, git2::Delta::Added) {
            FileSide::Missing
        } else {
            FileSide::present(side_path(&old, &path), side_content(&repository, &old))
        };
        let modified = if matches!(status, git2::Delta::Deleted) {
            FileSide::Missing
        } else {
            FileSide::present(side_path(&new, &path), side_content(&repository, &new))
        };
        files.push(ChangedFile::new(FileId::new(path), original, modified));
    }

    let comparison = Comparison::new(
        commit_comparison_id(&oid.to_string()),
        Snapshot::new(
            SnapshotId::new(match &baseline {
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

    let message = message_text(&commit);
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
    Ok(CommitReview {
        metadata: CommitMetadata {
            short_id: short(&oid.to_string()),
            author: author.name().unwrap_or("unknown author").to_owned(),
            authored_at: format_timestamp(when.seconds(), when.offset_minutes()),
            subject: message_subject,
            body,
        },
        comparison,
    })
}

/// The path this side had, which differs from the row's path after a rename.
fn side_path(file: &git2::DiffFile<'_>, fallback: &str) -> String {
    file.path()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_owned())
}

/// One side's approved content: text when it is UTF-8 within the read cap, and
/// an honest description of the content otherwise.
///
/// The bound is checked against the object header, which is authoritative and
/// reads no content: a delta's own size can still be zero before its content is
/// materialized, so trusting it would let a large blob be loaded in full. The
/// loaded blob's size is checked once more afterwards.
///
/// A binary blob, a side over [`MAX_TEXT_SIDE_BYTES`], a submodule pointer, or
/// an object that cannot be read is never presented as an empty text change.
fn side_content(repository: &git2::Repository, file: &git2::DiffFile<'_>) -> Content {
    if matches!(file.mode(), git2::FileMode::Commit) {
        // A submodule entry is a pointer to a commit in another repository: it
        // has no blob here and no size this repository can report.
        return Content::unloaded_unknown_size("application/vnd.git.submodule", "git/submodule");
    }
    let oid = file.id();
    let Ok(odb) = repository.odb() else {
        return unreadable_object();
    };
    let Ok((size, _kind)) = odb.read_header(oid) else {
        return unreadable_object();
    };
    let size = size as u64;
    if size > MAX_TEXT_SIDE_BYTES as u64 {
        return Content::unloaded("application/octet-stream", "git/blob", size);
    }
    let Ok(blob) = repository.find_blob(oid) else {
        return unreadable_object();
    };
    let loaded = blob.size() as u64;
    if loaded > MAX_TEXT_SIDE_BYTES as u64 {
        return Content::unloaded("application/octet-stream", "git/blob", loaded);
    }
    if blob.is_binary() {
        return Content::unloaded("application/octet-stream", "git/blob", loaded);
    }
    match std::str::from_utf8(blob.content()) {
        Ok(text) => Content::text(text),
        Err(_) => Content::unloaded("application/octet-stream", "git/blob", loaded),
    }
}

/// A side whose object exists but cannot be read.
///
/// No size is claimed: reporting "0 bytes" would describe an empty file, which
/// is a different fact from an object nobody could read.
fn unreadable_object() -> Content {
    Content::unloaded_unknown_size("application/octet-stream", "git/blob/unreadable")
}
