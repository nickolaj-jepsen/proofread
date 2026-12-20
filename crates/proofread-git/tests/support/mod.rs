// Each integration test is its own crate, so a test that arranges a fixture
// with only some of these helpers must not be reported as dead code.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use git2::{Oid, Repository, Signature, Time};
use tempfile::TempDir;

pub const AUTHOR: &str = "Ada Lovelace";
pub const AUTHOR_MAIL: &str = "ada@example.com";
/// 2024-03-04 09:12:00Z.
pub const AUTHORED_SECONDS: i64 = 1_709_543_520;
pub const AUTHORED_OFFSET_MINUTES: i32 = 60;
pub const AUTHORED_AT: &str = "2024-03-04 10:12";

pub enum Change {
    Text(&'static str, &'static str),
    Bytes(&'static str, &'static [u8]),
    OwnedText(&'static str, String),
    Delete(&'static str),
    Executable(&'static str),
    RawPath(&'static [u8], &'static [u8]),
    DeleteRawPath(&'static [u8]),
}

pub struct Fixture {
    dir: TempDir,
    repository: Repository,
}

impl Fixture {
    pub fn empty() -> Self {
        let dir = TempDir::new().expect("a temporary directory");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(dir.path(), &options).expect("a new repository");
        Self { dir, repository }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn commit(&self, message: &str, changes: &[Change]) -> Oid {
        self.commit_on("HEAD", message, changes)
    }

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

    pub fn head_oid(&self) -> Option<Oid> {
        self.repository.head().ok().and_then(|head| head.target())
    }

    pub fn worktree_bytes(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect(self.path(), self.path(), &mut files);
        files.sort();
        files
    }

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

    pub fn index_bytes(&self) -> Option<Vec<u8>> {
        std::fs::read(self.repository.path().join("index")).ok()
    }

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

    fn write_raw(&self, path: &[u8], bytes: &[u8]) {
        let full = self.path().join(raw_path(path));
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("a fixture directory");
        }
        std::fs::write(full, bytes).expect("write a raw-path fixture file");
    }

    fn remove_raw(&self, path: &[u8]) {
        std::fs::remove_file(self.path().join(raw_path(path)))
            .expect("delete a raw-path fixture file");
    }

    #[cfg(unix)]
    fn make_executable(&self, path: &str) {
        use std::os::unix::fs::PermissionsExt as _;

        let full = self.path().join(path);
        let permissions = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(full, permissions).expect("make a fixture file executable");
    }

    /// Windows keeps no such bit on a file: a test that reads the mode back is
    /// for Unix only.
    #[cfg(not(unix))]
    fn make_executable(&self, _path: &str) {}

    fn write(&self, path: &str, bytes: &[u8]) {
        let full = self.path().join(path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("a fixture directory");
        }
        std::fs::write(full, bytes).expect("write a fixture file");
    }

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

#[cfg(unix)]
fn raw_path(path: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStringExt as _;

    std::ffi::OsString::from_vec(path.to_vec()).into()
}

/// Windows names files in Unicode: a fixture path that is not UTF-8 is for
/// Unix only.
#[cfg(not(unix))]
fn raw_path(path: &[u8]) -> std::path::PathBuf {
    std::str::from_utf8(path)
        .expect("a fixture path Windows can name")
        .into()
}
