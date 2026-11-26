//! Temporary real repositories for the adapter's tests.
//!
//! Every fixture is a fresh repository under a unique temporary directory: the
//! adapter's tests never read or write a developer's own repositories.
//!
//! Each integration test is its own crate, so a test that arranges a fixture
//! with only some of these helpers must not be reported as dead code.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use git2::{Oid, Repository, Signature, Time};
use tempfile::TempDir;

/// Who authored every fixture commit, and when.
///
/// A fixed identity and timestamp make the expected metadata an independent
/// literal instead of a value recomputed the way the adapter reads it.
pub const AUTHOR: &str = "Ada Lovelace";
pub const AUTHOR_MAIL: &str = "ada@example.com";
/// 2024-03-04 09:12:00Z.
pub const AUTHORED_SECONDS: i64 = 1_709_543_520;
pub const AUTHORED_OFFSET_MINUTES: i32 = 60;
pub const AUTHORED_AT: &str = "2024-03-04 10:12";

/// One change a fixture commit makes.
pub enum Change {
    /// Write a text file with this content.
    Text(&'static str, &'static str),
    /// Write a file with these bytes.
    Bytes(&'static str, &'static [u8]),
    /// Write a text file whose content is built by the test.
    OwnedText(&'static str, String),
    /// Delete a file.
    Delete(&'static str),
    /// Mark a working file executable, so its staged entry carries mode 100755.
    Executable(&'static str),
    /// Write a file whose path is raw bytes, which Git allows and UTF-8 text
    /// cannot always spell.
    RawPath(&'static [u8], &'static [u8]),
    /// Delete a file whose path is raw bytes.
    DeleteRawPath(&'static [u8]),
}

/// A temporary repository on disk.
pub struct Fixture {
    dir: TempDir,
    repository: Repository,
}

impl Fixture {
    /// Create an empty repository whose `HEAD` is the unborn `main` branch.
    pub fn empty() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(dir.path(), &options).expect("a new repository");
        Self { dir, repository }
    }

    /// The directory holding the repository and its working tree.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The repository handle, for arranging fixture state.
    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    /// Write and stage `changes`, then commit them on `HEAD`.
    pub fn commit(&self, message: &str, changes: &[Change]) -> Oid {
        self.commit_on("HEAD", message, changes)
    }

    /// Write and stage `changes`, then commit them on `reference`.
    ///
    /// Arranging divergent history needs a commit that is not on `HEAD`, for
    /// example a local branch's own commit or a cached remote-tracking ref.
    pub fn commit_on(&self, reference: &str, message: &str, changes: &[Change]) -> Oid {
        for change in changes {
            match change {
                Change::Text(path, content) => {
                    self.write(path, content.as_bytes());
                }
                Change::Bytes(path, bytes) => {
                    self.write(path, bytes);
                }
                Change::OwnedText(path, content) => {
                    self.write(path, content.as_bytes());
                }
                Change::Delete(path) => {
                    std::fs::remove_file(self.path().join(path)).expect("delete a fixture file");
                }
                Change::Executable(path) => self.make_executable(path),
                Change::RawPath(path, bytes) => self.write_raw(path, bytes),
                Change::DeleteRawPath(path) => self.remove_raw(path),
            }
        }
        self.stage_all();
        let tree_id = {
            let mut index = self.repository.index().expect("a fixture index");
            index.write().expect("write the fixture index");
            index.write_tree().expect("write a fixture tree")
        };
        let tree = self.repository.find_tree(tree_id).expect("a fixture tree");
        let signature = self.signature();
        // The parent is whatever the named reference resolves to now. A
        // reference that is unborn (a fresh `HEAD`, or a branch created a
        // moment ago) makes this commit a root; anything else commits on top.
        let existing = self
            .repository
            .find_reference(reference)
            .ok()
            .and_then(|tip| tip.peel_to_commit().ok());
        let existing = existing.or_else(|| {
            (reference == "HEAD")
                .then(|| self.repository.head().ok()?.peel_to_commit().ok())
                .flatten()
        });
        let parents: Vec<git2::Commit<'_>> = existing.into_iter().collect();
        let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
        self.repository
            .commit(
                Some(reference),
                &signature,
                &signature,
                message,
                &tree,
                &parent_refs,
            )
            .expect("a fixture commit")
    }

    /// Commit a merge of two commits whose trees are already in the store.
    ///
    /// The merge commit's tree is the first parent's, so the fixture proves the
    /// adapter compares a merge against the parent it names rather than against
    /// whichever side happens to differ.
    pub fn merge(&self, first: Oid, second: Oid, message: &str) -> Oid {
        self.merge_on("HEAD", first, second, message)
    }

    /// Commit a merge of two commits on `reference`, keeping the first parent's
    /// tree.
    pub fn merge_on(&self, reference: &str, first: Oid, second: Oid, message: &str) -> Oid {
        let signature = self.signature();
        let first = self.repository.find_commit(first).expect("a merge parent");
        let second = self.repository.find_commit(second).expect("a merge parent");
        let tree = first.tree().expect("a merge tree");
        self.repository
            .commit(
                Some(reference),
                &signature,
                &signature,
                message,
                &tree,
                &[&first, &second],
            )
            .expect("a merge commit")
    }

    /// A tree built from these files, without touching the index or the
    /// working tree.
    ///
    /// It lets a fixture arrange a second branch, or a resolution both sides
    /// lack, while the checkout stays where it is.
    pub fn tree(&self, files: &[(&str, &str)]) -> Oid {
        let mut builder = self
            .repository
            .treebuilder(None)
            .expect("a fixture tree builder");
        for (path, content) in files {
            let blob = self
                .repository
                .blob(content.as_bytes())
                .expect("a fixture blob");
            builder
                .insert(*path, blob, 0o100644)
                .expect("a fixture tree entry");
        }
        builder.write().expect("a fixture tree")
    }

    /// Commit `tree` with explicit parents, updating `ref` when one is named.
    ///
    /// `None` leaves every ref alone, which is how a fixture makes a commit
    /// reachable only as another commit's parent.
    pub fn commit_tree(
        &self,
        message: &str,
        tree: Oid,
        parents: &[Oid],
        reference: Option<&str>,
    ) -> Oid {
        let tree = self.repository.find_tree(tree).expect("a fixture tree");
        let parents: Vec<git2::Commit<'_>> = parents
            .iter()
            .map(|oid| self.repository.find_commit(*oid).expect("a fixture parent"))
            .collect();
        let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
        let signature = self.signature();
        self.repository
            .commit(
                reference,
                &signature,
                &signature,
                message,
                &tree,
                &parent_refs,
            )
            .expect("a fixture commit")
    }

    /// Remove one loose object, so a read that needs it fails.
    ///
    /// The fixture writes loose objects only, and this is a temporary
    /// repository: removing one models a local object store that is incomplete,
    /// which no application read can repair.
    pub fn remove_loose_object(&self, oid: Oid) {
        let id = oid.to_string();
        let path = self
            .repository
            .path()
            .join("objects")
            .join(&id[..2])
            .join(&id[2..]);
        std::fs::remove_file(&path)
            .unwrap_or_else(|error| panic!("remove the loose object {}: {error}", path.display()));
    }

    /// The commit `HEAD` currently names, or `None` while it is unborn.
    pub fn head_oid(&self) -> Option<Oid> {
        self.repository.head().ok().and_then(|head| head.target())
    }

    /// The bytes of every file in the working tree, keyed by relative path.
    pub fn worktree_bytes(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect(self.path(), self.path(), &mut files);
        files.sort();
        files
    }

    /// Every ref's name and target, as durable repository state.
    pub fn refs(&self) -> Vec<(String, Oid)> {
        let mut refs: Vec<(String, Oid)> = self
            .repository
            .references()
            .expect("fixture refs")
            .map(|reference| {
                let reference = reference.expect("a fixture reference");
                (
                    reference.name().unwrap_or("").to_owned(),
                    reference.target().unwrap_or(Oid::ZERO_SHA1),
                )
            })
            .collect();
        refs.sort();
        refs
    }

    /// The raw index file, or `None` before anything was staged.
    pub fn index_bytes(&self) -> Option<Vec<u8>> {
        std::fs::read(self.repository.path().join("index")).ok()
    }

    /// Whether the empty-tree object exists in this repository's object store.
    pub fn has_empty_tree_object(&self) -> bool {
        let empty_tree =
            Oid::from_str("4b825dc642cb6eb9a060e54bf8d69288fbee4904").expect("a tree id");
        self.repository
            .odb()
            .expect("a fixture object database")
            .exists(empty_tree)
    }

    fn signature(&self) -> Signature<'static> {
        Signature::new(
            AUTHOR,
            AUTHOR_MAIL,
            &Time::new(AUTHORED_SECONDS, AUTHORED_OFFSET_MINUTES),
        )
        .expect("a fixture signature")
    }

    /// Write one file whose path is raw bytes.
    fn write_raw(&self, path: &[u8], bytes: &[u8]) {
        use std::os::unix::ffi::OsStringExt as _;

        let relative = std::path::PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()));
        let full = self.path().join(relative);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("a fixture directory");
        }
        std::fs::write(full, bytes).expect("write a raw-path fixture file");
    }

    /// Delete one file whose path is raw bytes.
    fn remove_raw(&self, path: &[u8]) {
        use std::os::unix::ffi::OsStringExt as _;

        let relative = std::path::PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()));
        std::fs::remove_file(self.path().join(relative)).expect("delete a raw-path fixture file");
    }

    /// Mark `path` executable in the working tree; staging records the mode.
    fn make_executable(&self, path: &str) {
        use std::os::unix::fs::PermissionsExt as _;

        let full = self.path().join(path);
        let permissions = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(full, permissions).expect("make a fixture file executable");
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let full = self.path().join(path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("a fixture directory");
        }
        std::fs::write(full, bytes).expect("write a fixture file");
    }

    /// Stage every working file, including deletions.
    fn stage_all(&self) {
        let mut index = self.repository.index().expect("a fixture index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("stage fixture files");
        index
            .update_all(["*"].iter(), None)
            .expect("refresh fixture files");
        index.write().expect("write the fixture index");
    }
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("a fixture entry");
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".git") {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else if let Ok(bytes) = std::fs::read(&path) {
            files.push((
                path.strip_prefix(root)
                    .expect("a relative path")
                    .to_path_buf(),
                bytes,
            ));
        }
    }
}
