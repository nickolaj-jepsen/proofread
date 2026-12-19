//! The copies of uncommitted files that a repository holds, which of them are
//! in use, and how old ones are deleted.
//!
//! Beside the store stand `lock`, which whoever adds or deletes a copy holds
//! alone, and `in-use/<id>`, which a running Proofread holds locked for as long
//! as it uses that copy. The system lets go of both when a process ends,
//! however it ends.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use git2::{ObjectType, Oid};

use crate::open::open_repository;
use crate::problem::Problem;

const FOLDER: &str = "proofread";

/// More files than these are not gone through.
const MAX_OBJECTS: usize = 500_000;

/// The same for every copy, so that its id is its content's.
pub(crate) const AUTHOR: &str = "Proofread";
pub(crate) const EMAIL: &str = "proofread@localhost";
pub(crate) const MESSAGE: &str = "Uncommitted changes\n";

pub(crate) fn folder_path(repository: &git2::Repository) -> PathBuf {
    repository.commondir().join(FOLDER)
}

pub(crate) fn store_path(repository: &git2::Repository) -> PathBuf {
    folder_path(repository).join("snapshots")
}

/// While it is there no Proofread deletes the copy.
#[derive(Debug)]
pub struct CopyInUse {
    id: String,
    _lock: File,
}

impl CopyInUse {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// `None` when there is no such copy, or no way to say that it is used.
pub fn use_copy(path: impl AsRef<Path>, id: &str) -> Option<CopyInUse> {
    let repository = open_repository(path.as_ref()).ok()?;
    let id = Oid::from_str(id).ok()?;
    let _alone = lock(&repository).ok()?;
    hold(&repository, id)
}

/// For who holds the lock.
fn hold(repository: &git2::Repository, id: Oid) -> Option<CopyInUse> {
    let id = id.to_string();
    let object = store_path(repository).join(object_file(&id));
    if !fs::symlink_metadata(object).is_ok_and(|found| found.is_file()) {
        return None;
    }
    let folder = folder_path(repository).join("in-use");
    fs::create_dir_all(&folder).ok()?;
    if !is_folder(&folder) {
        return None;
    }
    let file = open_to_lock(&folder.join(&id)).ok()?;
    file.lock_shared().ok()?;
    Some(CopyInUse { id, _lock: file })
}

/// Which of the copies that this process came upon last it holds, of each
/// place: between a copy being made or read and a review saying that it uses
/// it, nothing else does.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Last {
    MadeOf(PathBuf),
    BaseIn(PathBuf),
    HeadIn(PathBuf),
}

static LAST: Mutex<Option<HashMap<Last, CopyInUse>>> = Mutex::new(None);

/// For who holds the lock.
pub(crate) fn hold_last(repository: &git2::Repository, last: Last, id: Oid) {
    let held = hold(repository, id);
    let mut all = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let all = all.get_or_insert_default();
    match held {
        Some(held) => all.insert(last, held),
        None => all.remove(&last),
    };
}

/// Before it is read, so that it is not deleted meanwhile.
pub(crate) fn hold_read(repository: &git2::Repository, base: &str, head: &str) {
    if !is_folder(&store_path(repository)) {
        return;
    }
    let Ok(_alone) = lock(repository) else {
        return;
    };
    let place = folder_path(repository);
    for (last, id) in [
        (Last::BaseIn(place.clone()), base),
        (Last::HeadIn(place.clone()), head),
    ] {
        if let Ok(id) = Oid::from_str(id) {
            hold_last(repository, last, id);
        }
    }
}

/// Waits for whoever adds or deletes copies in the repository now.
pub(crate) fn lock(repository: &git2::Repository) -> io::Result<File> {
    let folder = folder_path(repository);
    if !is_folder(&folder) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let file = open_to_lock(&folder.join("lock"))?;
    file.lock()?;
    Ok(file)
}

/// It is never written, but a lock on some file systems needs it to be open for
/// that.
fn open_to_lock(path: &Path) -> io::Result<File> {
    if fs::symlink_metadata(path).is_ok_and(|found| !found.is_file()) {
        return Err(io::Error::other("it is not a file"));
    }
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false).open(path)
}

/// A link to one is not.
fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

fn object_file(id: &str) -> PathBuf {
    let (folder, name) = id.split_at(2);
    Path::new("objects").join(folder).join(name)
}

/// The copies one repository holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copies {
    /// The same for every worktree of the repository.
    pub repository: PathBuf,
    pub count: usize,
    /// What they take on the disk, in bytes.
    pub size: u64,
    pub old: OldCopies,
}

/// Those that can be deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OldCopies {
    copies: BTreeSet<Oid>,
    /// What a copy that was not finished, or not deleted to the end, left.
    left: BTreeSet<Oid>,
    size: u64,
}

impl OldCopies {
    pub fn count(&self) -> usize {
        self.copies.len()
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.copies.is_empty() && self.left.is_empty()
    }
}

/// How deleting ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    pub copies: usize,
    pub size: u64,
    /// The files that could not be deleted, and why the first could not.
    pub failed: usize,
    pub why: Option<String>,
}

/// What the repository holds, without changing anything. A copy whose id is in
/// `kept` is not an old one, unless it cannot be read anyway, and neither is
/// one that is in use. `None` when there are none.
pub fn read_copies(
    path: impl AsRef<Path>,
    kept: &HashSet<String>,
) -> Result<Option<Copies>, Problem> {
    let repository = open_repository(path.as_ref())?;
    let Some(store) = Store::open(&repository)? else {
        return Ok(None);
    };
    let old = store.old(kept);
    if store.files.is_empty() {
        return Ok(None);
    }
    let place = folder_path(&repository);
    Ok(Some(Copies {
        repository: place.parent().map(Path::to_path_buf).unwrap_or_default(),
        count: store.copies.len(),
        size: store.files.values().sum(),
        old,
    }))
}

/// Deletes those of `listed` that are still old. Nothing else is, whatever has
/// come since.
pub fn clear_copies(
    path: impl AsRef<Path>,
    listed: &OldCopies,
    kept: &HashSet<String>,
) -> Result<Cleared, Problem> {
    let repository = open_repository(path.as_ref())?;
    let place = folder_path(&repository);
    let _alone = lock(&repository).map_err(|error| {
        Problem::new(format!(
            "{} cannot be locked, so a copy there may be in use: {error}.",
            place.display()
        ))
    })?;
    let Some(store) = Store::open(&repository)? else {
        return Ok(Cleared::default());
    };
    Ok(store.clear(listed, &store.old(kept)))
}

struct Store {
    folder: PathBuf,
    repository: git2::Repository,
    /// What is in the store itself, with its size, and not what it borrows from
    /// the repository.
    files: HashMap<Oid, u64>,
    /// The tree of each, and whether all it needs to be read is there.
    copies: BTreeMap<Oid, (Oid, bool)>,
    /// Commits that are not copies of Proofread's.
    foreign: Vec<Oid>,
}

impl Store {
    fn open(of: &git2::Repository) -> Result<Option<Self>, Problem> {
        let (folder, objects) = (folder_path(of), store_path(of).join("objects"));
        let path = store_path(of);
        if fs::symlink_metadata(&folder).is_err() || fs::symlink_metadata(&path).is_err() {
            return Ok(None);
        }
        let failed = |why: &dyn std::fmt::Display| {
            Problem::new(format!("{} cannot be read: {why}", path.display()))
        };
        if ![&folder, &path, &objects]
            .into_iter()
            .all(|it| is_folder(it))
        {
            return Err(failed(&"it is not a folder of its own"));
        }
        let repository = git2::Repository::open_bare(&path).map_err(|error| failed(&error))?;
        let files = loose_files(&objects).map_err(|error| failed(&error))?;
        let (copies, foreign) = {
            let odb = repository.odb().map_err(|error| failed(&error))?;
            let is_commit =
                |id: &&Oid| matches!(odb.read_header(**id), Ok((_, ObjectType::Commit)));
            let mut copies = BTreeMap::new();
            let mut foreign = Vec::new();
            for id in files.keys().filter(is_commit) {
                let commit = repository.find_commit(*id).ok();
                match commit.filter(is_a_copy) {
                    Some(commit) => {
                        let tree = commit.tree_id();
                        let is_whole = odb.exists(tree)
                            && commit.parent_id(0).is_ok_and(|parent| odb.exists(parent));
                        copies.insert(*id, (tree, is_whole));
                    }
                    None => foreign.push(*id),
                }
            }
            (copies, foreign)
        };
        Ok(Some(Self {
            folder,
            repository,
            files,
            copies,
            foreign,
        }))
    }

    fn is_in_use(&self, id: Oid) -> bool {
        let file = self.folder.join("in-use").join(id.to_string());
        match File::open(file) {
            Ok(file) => !matches!(file.try_lock(), Ok(())),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }

    fn old(&self, kept: &HashSet<String>) -> OldCopies {
        let is_old = |(id, (_, is_whole)): &(&Oid, &(Oid, bool))| {
            !self.is_in_use(**id) && !(*is_whole && kept.contains(&id.to_string()))
        };
        let copies: BTreeSet<Oid> = self
            .copies
            .iter()
            .filter(is_old)
            .map(|(id, _)| *id)
            .collect();
        let all = self.reached_from(self.copies.keys());
        let left: BTreeSet<Oid> = self
            .files
            .keys()
            .filter(|id| !all.contains(id))
            .copied()
            .collect();
        let goes = self.only_of(&copies, &copies);
        let size = goes.iter().chain(&left).map(|id| self.files[id]).sum();
        OldCopies { copies, left, size }
    }

    /// What these copies have in the store that nothing has which stays when
    /// `going` go.
    fn only_of(&self, these: &BTreeSet<Oid>, going: &BTreeSet<Oid>) -> HashSet<Oid> {
        let stay = self.reached_from(self.copies.keys().filter(|id| !going.contains(id)));
        let mut only = self.trees_of(these.iter());
        only.extend(these);
        only.retain(|id| !stay.contains(id));
        only
    }

    /// What these copies, and what is not Proofread's, have in the store.
    fn reached_from<'a>(&'a self, copies: impl Iterator<Item = &'a Oid> + Clone) -> HashSet<Oid> {
        let commits = copies.chain(&self.foreign);
        let mut reached = self.trees_of(commits.clone());
        reached.extend(commits);
        reached
    }

    /// What is only borrowed is left out, with all under it: the repository has
    /// that too.
    fn trees_of<'a>(&self, commits: impl Iterator<Item = &'a Oid>) -> HashSet<Oid> {
        let tree_of = |id: &Oid| match self.copies.get(id) {
            Some((tree, _)) => Some(*tree),
            None => Some(self.repository.find_commit(*id).ok()?.tree_id()),
        };
        let mut reached = HashSet::new();
        let mut trees: Vec<Oid> = commits.filter_map(tree_of).collect();
        while let Some(id) = trees.pop() {
            if !self.files.contains_key(&id) || !reached.insert(id) {
                continue;
            }
            let Ok(tree) = self.repository.find_tree(id) else {
                continue;
            };
            for entry in tree.iter() {
                if entry.kind() == Some(ObjectType::Tree) {
                    trees.push(entry.id());
                } else if self.files.contains_key(&entry.id()) {
                    reached.insert(entry.id());
                }
            }
        }
        reached
    }

    fn clear(&self, listed: &OldCopies, now: &OldCopies) -> Cleared {
        let mut cleared = Cleared::default();
        let mut gone = BTreeSet::new();
        let asked: BTreeSet<Oid> = listed.copies.intersection(&now.copies).copied().collect();
        // Read while they are there.
        let theirs = self.trees_of(asked.iter());
        // The copy first: what is left of one is then known not to be one.
        for id in asked {
            if self.delete(id, &mut cleared) {
                fs::remove_file(self.folder.join("in-use").join(id.to_string())).ok();
                gone.insert(id);
                cleared.copies += 1;
            }
        }
        let stay = self.reached_from(self.copies.keys().filter(|id| !gone.contains(id)));
        let left = listed.left.intersection(&now.left);
        for id in theirs.iter().chain(left).filter(|id| !stay.contains(id)) {
            self.delete(*id, &mut cleared);
        }
        cleared
    }

    fn delete(&self, id: Oid, cleared: &mut Cleared) -> bool {
        let file = self
            .folder
            .join("snapshots")
            .join(object_file(&id.to_string()));
        let folder = file.parent().filter(|folder| is_folder(folder));
        let deleted = match folder {
            Some(_) => fs::remove_file(&file),
            None => Err(io::Error::other("its folder is not one any more")),
        };
        match deleted {
            Ok(()) => {
                cleared.size += self.files[&id];
                // Only goes when it is empty.
                folder.map(fs::remove_dir);
                true
            }
            Err(error) => {
                cleared.failed += 1;
                cleared.why.get_or_insert_with(|| error.to_string());
                false
            }
        }
    }
}

/// Found by name in the folders themselves, and through no link.
fn loose_files(objects: &Path) -> io::Result<HashMap<Oid, u64>> {
    let mut files = HashMap::new();
    for folder in fs::read_dir(objects)? {
        let folder = folder?;
        let Some(start) = folder.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if start.len() != 2 || !folder.file_type()?.is_dir() {
            continue;
        }
        for file in fs::read_dir(folder.path())? {
            let file = file?;
            let name = file.file_name();
            let id = name.to_str().filter(|name| name.len() == 38);
            let id = id.and_then(|name| Oid::from_str(&format!("{start}{name}")).ok());
            let Some(id) = id.filter(|_| file.file_type().is_ok_and(|it| it.is_file())) else {
                continue;
            };
            files.insert(id, file.metadata()?.len());
            if files.len() > MAX_OBJECTS {
                return Err(io::Error::other("it holds too many files"));
            }
        }
    }
    Ok(files)
}

fn is_a_copy(commit: &git2::Commit<'_>) -> bool {
    let author = commit.author();
    author.name_bytes() == AUTHOR.as_bytes()
        && author.email_bytes() == EMAIL.as_bytes()
        && author.when().seconds() == 0
        && commit.message_bytes() == MESSAGE.as_bytes()
        && commit.parent_count() == 1
}
