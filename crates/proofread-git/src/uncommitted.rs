//! What a checkout holds that no commit does: its staged and unstaged changes.
//!
//! Two comparisons describe it, as `git status` does. The *staged* one is
//! `HEAD`'s tree against the index, and the *unstaged* one is the index against
//! the files on disk, untracked files included and ignored ones not. A file
//! changed in both is in both, with different sides.
//!
//! Everything here is a read. The index is never refreshed or written, no
//! object is stored for a file on disk, and no file is touched.
//!
//! # Files on disk have no object
//!
//! An unstaged side is read from disk, under the same bounds and descriptions
//! as a blob. Its text is what Git would store, not the raw bytes: a checkout
//! that converts line endings would otherwise show every line of a file as
//! changed. libgit2 applies that conversion when it makes a patch and offers no
//! other way to ask for it, so the text is put together from a patch whose
//! context is the whole file.
//!
//! # A fingerprint instead of a revision
//!
//! Files on disk have no revision to pin. [`UncommittedChanges::fingerprint`]
//! stands in for one: it is made from each change's paths, modes and index
//! entries, and from the size and modification time of each file on disk, so it
//! moves when the changes do and costs no read of their content.

use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use proofread_comparison::{
    ChangedFile, Comparison, ComparisonId, Content, FileSide, SideFacts, Snapshot, SnapshotId,
};

use crate::MAX_TEXT_SIDE_BYTES;
use crate::commit::{
    blob_content, bytes_content, changed_files, display_path, file_id, find_renames, mode_text,
    side_content, side_facts, side_path, submodule_content, too_large, unreadable_object,
};
use crate::open::{open_repository, short};
use crate::problem::Problem;

/// Which of a checkout's two sets of uncommitted changes is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UncommittedSide {
    /// `HEAD` against the index: what the next commit would hold.
    Staged,
    /// The index against the files on disk, untracked files included.
    Unstaged,
}

/// How much one checkout has that is not committed, and what it stands on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UncommittedChanges {
    staged: usize,
    unstaged: usize,
    conflicted: usize,
    head: Option<String>,
    fingerprint: String,
}

impl UncommittedChanges {
    /// How many files are staged.
    pub fn staged(&self) -> usize {
        self.staged
    }

    /// How many files on disk differ from the index, untracked ones included
    /// and those in conflict not.
    pub fn unstaged(&self) -> usize {
        self.unstaged
    }

    /// How many files a merge left in conflict.
    pub fn conflicted(&self) -> usize {
        self.conflicted
    }

    /// Whether everything in the checkout is committed.
    pub fn is_empty(&self) -> bool {
        self.staged + self.unstaged + self.conflicted == 0
    }

    /// How many files `side`'s comparison holds. A file in conflict is read on
    /// disk, so it is with the unstaged ones.
    pub fn files(&self, side: UncommittedSide) -> usize {
        match side {
            UncommittedSide::Staged => self.staged,
            UncommittedSide::Unstaged => self.unstaged + self.conflicted,
        }
    }

    /// The full id of the commit the checkout stands on, absent while its
    /// `HEAD` is unborn.
    pub fn head(&self) -> Option<&str> {
        self.head.as_deref()
    }

    /// An opaque value that differs once the changes do.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

/// One side of a checkout's uncommitted changes, as a comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UncommittedReview {
    changes: UncommittedChanges,
    comparison: Comparison,
}

impl UncommittedReview {
    /// What the checkout held when the comparison was read.
    pub fn changes(&self) -> &UncommittedChanges {
        &self.changes
    }

    /// The comparison itself.
    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }
}

/// The identity of the uncommitted changes of the checkout at `path`, whatever
/// they are now. The comparisons read from them have identities of their own,
/// because what they hold changes.
pub fn uncommitted_id(path: &Path) -> ComparisonId {
    ComparisonId::new(format!(
        "git/uncommitted/{}",
        hash(path.as_os_str().as_bytes())
    ))
}

/// Count what the checkout at `path` has not committed. A bare repository has
/// no files, so it has nothing uncommitted.
pub fn read_uncommitted(path: impl AsRef<Path>) -> Result<UncommittedChanges, Problem> {
    let repository = open_repository(path.as_ref())?;
    let Some(checkout) = Checkout::read(&repository)? else {
        return Ok(UncommittedChanges {
            staged: 0,
            unstaged: 0,
            conflicted: 0,
            head: None,
            fingerprint: String::new(),
        });
    };
    Ok(checkout.changes())
}

/// Read one side of what the checkout at `path` has not committed.
pub fn read_uncommitted_side(
    path: impl AsRef<Path>,
    side: UncommittedSide,
) -> Result<UncommittedReview, Problem> {
    let path = path.as_ref();
    let repository = open_repository(path)?;
    let checkout = Checkout::read(&repository)?
        .ok_or_else(|| Problem::new("A bare repository has no files to change."))?;
    // Stated before any content is read: a file that changes meanwhile makes
    // the next count differ, so the comparison is known to be behind.
    let changes = checkout.changes();
    let fingerprint = changes.fingerprint();
    let index = || SnapshotId::new(format!("git/index/{fingerprint}"));
    let (token, original, modified, files) = match side {
        UncommittedSide::Staged => (
            "staged",
            match &checkout.tree {
                Some(tree) => Snapshot::new(
                    SnapshotId::new(format!("git/tree/{}", tree.id())),
                    changes.head().map_or_else(|| "HEAD".to_owned(), short),
                ),
                None => Snapshot::new(SnapshotId::new("git/empty-tree"), "Empty tree"),
            },
            Snapshot::new(index(), "Index"),
            changed_files(&repository, &checkout.staged)?,
        ),
        UncommittedSide::Unstaged => (
            "unstaged",
            Snapshot::new(index(), "Index"),
            Snapshot::new(
                SnapshotId::new(format!("git/files/{fingerprint}")),
                "Files on disk",
            ),
            checkout.unstaged_files()?,
        ),
    };
    let id = uncommitted_id(path);
    let comparison = Comparison::new(
        ComparisonId::new(format!("{}/{token}/{fingerprint}", id.as_str())),
        original,
        modified,
        files,
    );
    Ok(UncommittedReview {
        changes,
        comparison,
    })
}

/// A checkout's two diffs, read together so they describe one index.
pub(crate) struct Checkout<'repo> {
    repository: &'repo git2::Repository,
    workdir: PathBuf,
    index: git2::Index,
    head: Option<String>,
    tree: Option<git2::Tree<'repo>>,
    staged: git2::Diff<'repo>,
    unstaged: git2::Diff<'repo>,
}

impl<'repo> Checkout<'repo> {
    /// Read the checkout `repository` was opened from, or `None` when it is
    /// bare.
    pub(crate) fn read(repository: &'repo git2::Repository) -> Result<Option<Self>, Problem> {
        let Some(workdir) = repository.workdir().map(Path::to_path_buf) else {
            return Ok(None);
        };
        let failed =
            |error: git2::Error| Problem::new(format!("The changes could not be read: {error}"));
        let commit = match repository.head() {
            Ok(head) => Some(head.peel_to_commit().map_err(failed)?),
            Err(error)
                if matches!(
                    error.code(),
                    git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
                ) =>
            {
                None
            }
            Err(error) => return Err(failed(error)),
        };
        let tree = commit
            .as_ref()
            .map(git2::Commit::tree)
            .transpose()
            .map_err(failed)?;
        let index = repository.index().map_err(failed)?;

        let mut options = git2::DiffOptions::new();
        options
            .max_size(MAX_TEXT_SIDE_BYTES as i64)
            .include_typechange(true);
        let mut staged = repository
            .diff_tree_to_index(tree.as_ref(), Some(&index), Some(&mut options))
            .map_err(failed)?;
        find_renames(repository, &mut staged).map_err(failed)?;

        // No renames are looked for among the files on disk: Git itself lists a
        // moved file that is not staged as one deleted and one untracked.
        let mut options = git2::DiffOptions::new();
        options
            .max_size(MAX_TEXT_SIDE_BYTES as i64)
            .include_typechange(true)
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true)
            .context_lines(u32::MAX);
        let unstaged = repository
            .diff_index_to_workdir(Some(&index), Some(&mut options))
            .map_err(failed)?;
        Ok(Some(Self {
            repository,
            workdir,
            index,
            head: commit.map(|commit| commit.id().to_string()),
            tree,
            staged,
            unstaged,
        }))
    }

    /// The directory the checkout's files are in.
    pub(crate) fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// Every path whose file on disk is not what the index holds, once each.
    pub(crate) fn unstaged_paths(&self) -> BTreeSet<PathBuf> {
        self.unstaged
            .deltas()
            .filter(is_change)
            // A directory is named with a slash at its end, which an index
            // does not take.
            .filter_map(|delta| Some(delta_path(&delta)?.components().collect()))
            .collect()
    }

    pub(crate) fn changes(&self) -> UncommittedChanges {
        let mut framed = Framed::default();
        framed.part(self.head.as_deref().unwrap_or_default().as_bytes());
        let mut staged = 0;
        for delta in self.staged.deltas().filter(is_staged) {
            staged += 1;
            framed.delta(&delta);
        }
        let mut unstaged = BTreeSet::new();
        let mut conflicted = BTreeSet::new();
        for delta in self.unstaged.deltas().filter(is_change) {
            framed.delta(&delta);
            let Some(path) = delta_path(&delta) else {
                continue;
            };
            if let Ok(found) = std::fs::symlink_metadata(self.workdir.join(path)) {
                framed.part(&found.len().to_le_bytes());
                framed.part(&found.mtime().to_le_bytes());
                framed.part(&found.mtime_nsec().to_le_bytes());
            }
            if delta.status() == git2::Delta::Conflicted {
                conflicted.insert(path.to_path_buf());
            } else {
                unstaged.insert(path.to_path_buf());
            }
        }
        unstaged.retain(|path| !conflicted.contains(path));
        UncommittedChanges {
            staged,
            unstaged: unstaged.len(),
            conflicted: conflicted.len(),
            head: self.head.clone(),
            fingerprint: hash(&framed.bytes),
        }
    }

    /// Every file that differs between the index and the disk, with both sides.
    fn unstaged_files(&self) -> Result<Vec<ChangedFile>, Problem> {
        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        for (at, delta) in self.unstaged.deltas().enumerate() {
            let Some(path) = delta_path(&delta).filter(|_| is_change(&delta)) else {
                continue;
            };
            // A conflict may be listed once for each side of the merge.
            if !seen.insert(path.to_path_buf()) {
                continue;
            }
            let shown = display_path(path);
            let (old, new) = (delta.old_file(), delta.new_file());
            let conflicted = delta.status() == git2::Delta::Conflicted;
            let original = match delta.status() {
                git2::Delta::Untracked | git2::Delta::Added => FileSide::Missing,
                git2::Delta::Conflicted => self.ours(path, &shown),
                _ => FileSide::present_with(
                    side_path(&old, &shown),
                    side_content(self.repository, &old),
                    side_facts(&old),
                ),
            };
            let on_disk = std::fs::symlink_metadata(self.workdir.join(path));
            let modified = match on_disk {
                // Deleted, or gone since the diff was made.
                Err(_) => FileSide::Missing,
                Ok(_) if delta.status() == git2::Delta::Deleted => FileSide::Missing,
                Ok(found) => {
                    let content = self.disk_content(at, path, &found, &original);
                    let mut facts = SideFacts::new();
                    if !conflicted {
                        facts = facts.with_mode(mode_text(new.mode()));
                    }
                    // The id Git would store the content under, so an unchanged
                    // file with a new mode is known to be unchanged.
                    facts = match &content {
                        Content::Text(_) | Content::Artifact(_) => {
                            facts.with_identity(hash(content.bytes()))
                        }
                        Content::Unloaded(_) => facts,
                    };
                    FileSide::present_with(shown.clone(), content, facts)
                }
            };
            if original.version().is_none() && modified.version().is_none() {
                continue;
            }
            let id = file_id(
                original.version().is_some().then_some(path),
                modified.version().is_some().then_some(path),
            );
            files.push(ChangedFile::new(id, original, modified));
        }
        Ok(files)
    }

    /// The checkout's own side of a file in conflict, which is what its file on
    /// disk, markers and all, is read against.
    fn ours(&self, path: &Path, shown: &str) -> FileSide {
        // Stage 2 is "ours" in Git's index.
        match self.index.get_path(path, 2) {
            Some(entry) => FileSide::present_with(
                shown,
                blob_content(self.repository, entry.id),
                SideFacts::new().with_identity(entry.id.to_string()),
            ),
            None => FileSide::Missing,
        }
    }

    /// The content of the file on disk behind the unstaged change `at`.
    fn disk_content(
        &self,
        at: usize,
        path: &Path,
        found: &std::fs::Metadata,
        original: &FileSide,
    ) -> Content {
        let full = self.workdir.join(path);
        if found.is_dir() {
            // A submodule, or another repository inside this one.
            return submodule_content();
        }
        if found.is_symlink() {
            return std::fs::read_link(&full).map_or_else(
                |_| unreadable_object(),
                |target| bytes_content(target.as_os_str().as_bytes(), false),
            );
        }
        if !found.is_file() {
            return unreadable_object();
        }
        if found.len() > MAX_TEXT_SIDE_BYTES as u64 {
            return too_large(found.len());
        }
        if let Some(text) = self.stored_text(at, original) {
            return bytes_content(&text, false);
        }
        match std::fs::read(&full) {
            Ok(bytes) if bytes.len() > MAX_TEXT_SIDE_BYTES => too_large(bytes.len() as u64),
            Ok(bytes) => bytes_content(&bytes, bytes.contains(&0)),
            Err(_) => unreadable_object(),
        }
    }

    /// The text Git would store for the unstaged change `at`, from a patch that
    /// holds the whole file, or `None` when there is no such patch: the file is
    /// binary, in conflict, or could not be read.
    fn stored_text(&self, at: usize, original: &FileSide) -> Option<Vec<u8>> {
        let patch = git2::Patch::from_diff(&self.unstaged, at).ok()??;
        let delta = patch.delta();
        if delta.flags().is_binary() || delta.status() == git2::Delta::Conflicted {
            return None;
        }
        if patch.num_hunks() == 0 {
            // Nothing but the mode changed, or the file is new and empty.
            return match original.version() {
                Some(version) => version.content().as_text().map(|text| text.into()),
                None => None,
            };
        }
        let mut text = Vec::new();
        for hunk in 0..patch.num_hunks() {
            for line in 0..patch.num_lines_in_hunk(hunk).ok()? {
                let line = patch.line_in_hunk(hunk, line).ok()?;
                if matches!(line.origin(), ' ' | '+') {
                    text.extend_from_slice(line.content());
                }
            }
        }
        Some(text)
    }
}

/// Whether a delta of the staged diff is a staged change. A file in conflict is
/// not staged: it has no one entry in the index.
fn is_staged(delta: &git2::DiffDelta<'_>) -> bool {
    is_change(delta) && delta.status() != git2::Delta::Conflicted
}

fn is_change(delta: &git2::DiffDelta<'_>) -> bool {
    !matches!(
        delta.status(),
        git2::Delta::Unmodified | git2::Delta::Ignored
    )
}

fn delta_path<'a>(delta: &git2::DiffDelta<'a>) -> Option<&'a Path> {
    delta.new_file().path().or_else(|| delta.old_file().path())
}

/// Git's own hash of `bytes` as a blob, made in memory: nothing is stored.
fn hash(bytes: &[u8]) -> String {
    git2::Oid::hash_object(git2::ObjectType::Blob, bytes)
        .expect("hashing bytes in memory cannot fail")
        .to_string()
}

/// Parts framed by their length, so no two lists of parts read the same.
#[derive(Default)]
struct Framed {
    bytes: Vec<u8>,
}

impl Framed {
    fn part(&mut self, part: &[u8]) {
        self.bytes
            .extend_from_slice(&(part.len() as u64).to_le_bytes());
        self.bytes.extend_from_slice(part);
    }

    fn delta(&mut self, delta: &git2::DiffDelta<'_>) {
        self.part(format!("{:?}", delta.status()).as_bytes());
        for side in [delta.old_file(), delta.new_file()] {
            self.part(side.path_bytes().unwrap_or_default());
            self.part(side.id().as_bytes());
            self.part(mode_text(side.mode()).as_bytes());
        }
    }
}
