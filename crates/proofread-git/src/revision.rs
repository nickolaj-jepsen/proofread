//! A whole revision, straight from Git objects: what `.gitattributes` asks for,
//! such as `export-ignore` or a filter, is not done, and nothing is checked out.
//!
//! The trees are hostile: whoever wrote the branch wrote them, and Git itself
//! only refuses the names and modes that lead out of a folder when it checks
//! one out.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs;
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use git2::{ObjectType, Oid};
use proofread_comparison::SnapshotId;

use crate::open::open_repository;
use crate::problem::Problem;

struct Bounds {
    /// Of all the files together.
    bytes: u64,
    /// Files, folders and what is skipped.
    entries: usize,
    /// A larger file is skipped.
    file_bytes: usize,
}

const BOUNDS: Bounds = Bounds {
    bytes: 512 * 1024 * 1024,
    entries: 200_000,
    file_bytes: 8 * 1024 * 1024,
};

/// What is deeper, or has a longer path in the tree, is skipped.
const MAX_DEPTH: usize = 100;
const MAX_PATH_BYTES: usize = 1024;
const MAX_NAME_BYTES: usize = 255;

const MAX_TREE_BYTES: usize = 64 * 1024 * 1024;

/// As many links as Linux follows in one path.
const MAX_HOPS: usize = 40;
/// Names looked up for all the links of a tree together.
const MAX_LINK_STEPS: usize = 1_000_000;

const WRITERS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrittenTree {
    /// With the links.
    pub files: usize,
    /// Submodules, files that are too large, links that lead nowhere in the
    /// tree and names that are not safe. A folder counts as one.
    pub skipped: usize,
}

/// The tree object a side of a comparison shows, when it shows one: the index
/// and the files on disk have none, nor has a side that a forge described.
pub fn tree_in(id: &SnapshotId) -> Option<&str> {
    let tree = id.as_str().strip_prefix("git/tree/")?;
    is_full_id(tree).then_some(tree)
}

/// `None` when the commit is not in the repository.
pub fn tree_of(repository: impl AsRef<Path>, commit: &str) -> Result<Option<String>, Problem> {
    let id = full_id(commit)?;
    let repository = open_repository(repository.as_ref())?;
    match repository.find_commit(id) {
        Ok(commit) => Ok(Some(commit.tree_id().to_string())),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(Problem::new(format!(
            "Commit {commit} could not be read: {error}"
        ))),
    }
}

/// One file of a tree, of at most `most` bytes. No link is followed.
pub fn read_tree_file(
    repository: impl AsRef<Path>,
    tree: &str,
    path: &str,
    most: usize,
) -> Result<Vec<u8>, Problem> {
    let missing = || Problem::new(format!("{path} is not in this revision."));
    let mut id = full_id(tree)?;
    let repository = open_repository(repository.as_ref())?;
    let mut names = path.split('/').peekable();
    while let Some(name) = names.next() {
        let tree = read_tree(&repository, id)?;
        let entry = tree.get_name_bytes(name.as_bytes()).ok_or_else(&missing)?;
        id = entry.id();
        match (Kind::of(&entry), names.peek()) {
            (Kind::Folder, Some(_)) => {}
            (Kind::File, None) => {
                let (size, _) = header(&repository, id, path)?;
                if size > most {
                    return Err(Problem::new(format!(
                        "{path} can't be shown: it is larger than {} KB.",
                        most / 1024
                    )));
                }
                let blob = repository
                    .find_blob(id)
                    .map_err(|error| unreadable(path, &error))?;
                return Ok(blob.content().to_vec());
            }
            (_, None) => return Err(Problem::new(format!("{path} is not a file."))),
            (_, Some(_)) => return Err(missing()),
        }
    }
    Err(missing())
}

/// Writes the files of a tree object into `folder`, which is there and empty.
/// Nothing is written when the tree is too large; after another problem a part
/// of it may be there.
///
/// No file is executable, and only the user may read them.
pub fn write_tree(
    repository: impl AsRef<Path>,
    tree: &str,
    folder: &Path,
) -> Result<WrittenTree, Problem> {
    write_within(repository.as_ref(), tree, folder, &BOUNDS)
}

fn write_within(
    path: &Path,
    tree: &str,
    folder: &Path,
    bounds: &Bounds,
) -> Result<WrittenTree, Problem> {
    let id = full_id(tree)?;
    let failed =
        |error: io::Error| Problem::new(format!("{} could not be used: {error}", folder.display()));
    // A link to a folder is not one.
    if !fs::symlink_metadata(folder).map_err(failed)?.is_dir()
        || fs::read_dir(folder).map_err(failed)?.next().is_some()
    {
        return Err(Problem::new(format!(
            "{} is not an empty folder.",
            folder.display()
        )));
    }
    let repository = open_repository(path)?;
    let plan = Plan::of(&repository, id, bounds)?;
    drop(repository);

    // The links come last, so that no folder or file is written through one.
    let builder = private_folders();
    for name in &plan.folders {
        match builder.create(folder.join(name)) {
            // Two names that differ in case only, where that is no difference.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => made.map_err(|error| unwritten(name, &error))?,
        }
    }
    let files = write_files(path, folder, &plan.files, bounds.file_bytes)?;
    let links = write_links(folder, &plan)?;
    let planned = plan.files.len() + plan.links.len();
    Ok(WrittenTree {
        files: files + links,
        skipped: plan.skipped + planned - files - links,
    })
}

enum Node {
    Folder,
    File,
    Link(String),
}

/// What is to be written, by its path in the tree.
#[derive(Default)]
struct Plan {
    nodes: HashMap<String, Node>,
    /// Each after the one it is in.
    folders: Vec<String>,
    files: Vec<(Oid, String)>,
    links: Vec<String>,
    skipped: usize,
}

impl Plan {
    fn of(repository: &git2::Repository, tree: Oid, bounds: &Bounds) -> Result<Self, Problem> {
        let mut plan = Self::default();
        let (mut entries, mut bytes) = (0, 0_u64);
        let mut trees = vec![(tree, String::new(), 1)];
        while let Some((id, folder, depth)) = trees.pop() {
            for entry in read_tree(repository, id)?.iter() {
                entries += 1;
                if entries > bounds.entries {
                    return Err(Problem::new(format!(
                        "This revision is too large to copy: it has more than {} files.",
                        bounds.entries
                    )));
                }
                let Some(path) = safe_path(&folder, entry.name_bytes()) else {
                    plan.skipped += 1;
                    continue;
                };
                // A tree can name two things the same.
                let Entry::Vacant(place) = plan.nodes.entry(path.clone()) else {
                    plan.skipped += 1;
                    continue;
                };
                let id = entry.id();
                match Kind::of(&entry) {
                    Kind::Folder if depth < MAX_DEPTH => {
                        place.insert(Node::Folder);
                        plan.folders.push(path.clone());
                        trees.push((id, path, depth + 1));
                    }
                    Kind::File => {
                        let (size, _) = header(repository, id, &path)?;
                        if size > bounds.file_bytes {
                            plan.skipped += 1;
                            continue;
                        }
                        bytes += size as u64;
                        if bytes > bounds.bytes {
                            return Err(Problem::new(format!(
                                "This revision is too large to copy: its files are more than {} MB.",
                                bounds.bytes / (1024 * 1024)
                            )));
                        }
                        place.insert(Node::File);
                        plan.files.push((id, path));
                    }
                    Kind::Link => match link_target(repository, id, &path)? {
                        Some(target) => {
                            place.insert(Node::Link(target));
                            plan.links.push(path);
                        }
                        None => plan.skipped += 1,
                    },
                    Kind::Folder | Kind::Other => plan.skipped += 1,
                }
            }
        }
        Ok(plan)
    }

    /// Whether a link ends at something in the tree and never leaves it on the
    /// way, as the system would follow it: through the other links.
    fn stays_inside(&self, link: &str, steps: &mut usize) -> bool {
        let mut at = parent(link).to_owned();
        let Some(Node::Link(target)) = self.nodes.get(link) else {
            return false;
        };
        let mut hops = 1;
        let mut left: Vec<&str> = Vec::new();
        let mut follow = target;
        loop {
            if follow.is_empty() || follow.starts_with('/') || hops > MAX_HOPS {
                return false;
            }
            left.extend(follow.rsplit('/'));
            follow = loop {
                let Some(name) = left.pop() else {
                    return true;
                };
                if *steps == 0 {
                    return false;
                }
                *steps -= 1;
                match name {
                    "" | "." => continue,
                    ".." if at.is_empty() => return false,
                    ".." => {
                        at.truncate(parent(&at).len());
                        continue;
                    }
                    _ => {}
                }
                let folder = at.len();
                if folder > 0 {
                    at.push('/');
                }
                at.push_str(name);
                match self.nodes.get(&at) {
                    Some(Node::Folder) => {}
                    Some(Node::File) => return left.is_empty(),
                    Some(Node::Link(target)) => {
                        at.truncate(folder);
                        hops += 1;
                        break target;
                    }
                    None => return false,
                }
            };
        }
    }
}

fn write_files(
    repository: &Path,
    folder: &Path,
    files: &[(Oid, String)],
    most: usize,
) -> Result<usize, Problem> {
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let write = || -> Result<usize, Problem> {
        // Each has its own: a repository is not shared between threads.
        let repository = open_repository(repository)?;
        let odb = repository
            .odb()
            .map_err(|error| unreadable("The repository", &error))?;
        let mut written = 0;
        while !stop.load(Ordering::Relaxed)
            && let Some((id, path)) = files.get(next.fetch_add(1, Ordering::Relaxed))
        {
            let object = odb.read(*id).map_err(|error| unreadable(path, &error))?;
            if object.kind() != ObjectType::Blob || object.len() > most {
                continue;
            }
            // Never through a link, nor over anything.
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(folder.join(path)) {
                Ok(mut file) => {
                    file.write_all(object.data())
                        .map_err(|error| unwritten(path, &error))?;
                    written += 1;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(unwritten(path, &error)),
            }
        }
        Ok(written)
    };
    let write = || write().inspect_err(|_| stop.store(true, Ordering::Relaxed));
    std::thread::scope(|scope| {
        let writers: Vec<_> = (0..WRITERS.min(files.len()))
            .map(|_| scope.spawn(write))
            .collect();
        writers
            .into_iter()
            .map(|writer| {
                writer
                    .join()
                    .unwrap_or_else(|_| Err(Problem::new("The files could not be written.")))
            })
            .sum()
    })
}

fn write_links(folder: &Path, plan: &Plan) -> Result<usize, Problem> {
    let mut steps = MAX_LINK_STEPS;
    let mut written = Vec::new();
    for path in &plan.links {
        let Some(Node::Link(target)) = plan.nodes.get(path) else {
            continue;
        };
        if !plan.stays_inside(path, &mut steps) {
            continue;
        }
        let link = folder.join(path);
        match make_link(target, &link) {
            Ok(()) => written.push(link),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::Unsupported
                ) => {}
            Err(error) => return Err(unwritten(path, &error)),
        }
    }
    // Asked of the system too: where names that differ in case are the same,
    // another link than the tree says may be on the way.
    let root = folder
        .canonicalize()
        .map_err(|error| unwritten("The folder", &error))?;
    let outside: Vec<_> = written
        .iter()
        .filter(|link| !link.canonicalize().is_ok_and(|end| end.starts_with(&root)))
        .collect();
    for link in &outside {
        fs::remove_file(link).map_err(|error| unwritten("A link", &error))?;
    }
    Ok(written.len() - outside.len())
}

/// Folders only their owner may enter. Windows has no such mode: there they
/// have the access of the folder they are made in.
pub(crate) fn private_folders() -> fs::DirBuilder {
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

#[cfg(unix)]
fn make_link(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Windows makes a link only for an administrator or in developer mode, and
/// must be told whether it leads to a file or a folder: it is skipped there.
#[cfg(not(unix))]
fn make_link(_: &str, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

enum Kind {
    Folder,
    File,
    Link,
    /// A submodule, or a mode that Git does not write.
    Other,
}

impl Kind {
    fn of(entry: &git2::TreeEntry<'_>) -> Self {
        match entry.filemode_raw() & 0o170_000 {
            0o040_000 => Self::Folder,
            0o100_000 => Self::File,
            0o120_000 => Self::Link,
            _ => Self::Other,
        }
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// `None` for a name that is not one plain name, or not text: a language server
/// cannot be asked about that.
fn safe_path(folder: &str, name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    let is_plain = !matches!(name, "" | "." | "..")
        && name.len() <= MAX_NAME_BYTES
        && !name.contains(['/', '\0'])
        && !is_git_folder(name)
        && (!cfg!(windows) || windows_can_name(name));
    let path = match folder {
        "" => name.to_owned(),
        folder => format!("{folder}/{name}"),
    };
    (is_plain && path.len() <= MAX_PATH_BYTES).then_some(path)
}

/// Whether Windows makes a file of this name and of no other, by the rules of
/// Git's `core.protectNTFS`: `\` and `:` are parts of a path there, dots and
/// spaces at the end are left out, and names such as `CON` are its devices.
fn windows_can_name(name: &str) -> bool {
    const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let numbered = |prefix: &str| {
        stem.len() == 4
            && stem.is_ascii()
            && stem[..3].eq_ignore_ascii_case(prefix)
            && stem[3..].chars().all(|digit| digit.is_ascii_digit())
    };
    !name.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        && !name.chars().any(char::is_control)
        && !name.ends_with(['.', ' '])
        && !DEVICES
            .iter()
            .any(|device| stem.eq_ignore_ascii_case(device))
        && !numbered("COM")
        && !numbered("LPT")
}

/// Whether some file system takes this name for `.git`. The rules are those of
/// libgit2 1.9.7 (`src/libgit2/path.c`), which does not offer them to others.
fn is_git_folder(name: &str) -> bool {
    // HFS+ leaves these out when it compares names.
    let name: String = name
        .chars()
        .filter(|letter| {
            !matches!(letter,
                '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{206a}'..='\u{206f}' | '\u{feff}')
        })
        .collect();
    // NTFS leaves out dots and spaces at the end, takes what is after a colon
    // for a stream of the file, and gives `.git` a short name.
    let end = name.find([':', '\\']).unwrap_or(name.len());
    let name = name[..end].trim_end_matches(['.', ' ']);
    name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case("git~1")
}

fn link_target(
    repository: &git2::Repository,
    id: Oid,
    path: &str,
) -> Result<Option<String>, Problem> {
    let (size, kind) = header(repository, id, path)?;
    if size > MAX_PATH_BYTES || kind != ObjectType::Blob {
        return Ok(None);
    }
    let blob = repository
        .find_blob(id)
        .map_err(|error| unreadable(path, &error))?;
    Ok(std::str::from_utf8(blob.content())
        .ok()
        .filter(|target| !target.contains('\0'))
        .map(str::to_owned))
}

fn read_tree(repository: &git2::Repository, id: Oid) -> Result<git2::Tree<'_>, Problem> {
    let name = format!("The tree {id}");
    let (size, _) = header(repository, id, &name)?;
    if size > MAX_TREE_BYTES {
        return Err(Problem::new(format!("{name} is too large to read.")));
    }
    repository
        .find_tree(id)
        .map_err(|error| unreadable(&name, &error))
}

/// Read before the object is: it says how large that is.
fn header(
    repository: &git2::Repository,
    id: Oid,
    name: &str,
) -> Result<(usize, ObjectType), Problem> {
    repository
        .odb()
        .and_then(|odb| odb.read_header(id))
        .map_err(|error| unreadable(name, &error))
}

fn unreadable(name: &str, error: &git2::Error) -> Problem {
    Problem::new(if error.code() == git2::ErrorCode::NotFound {
        format!("{name} is not in the repository. Fetch it, then try again.")
    } else {
        format!("{name} could not be read from the repository: {error}")
    })
}

fn unwritten(name: &str, error: &io::Error) -> Problem {
    Problem::new(format!("{name} could not be written: {error}"))
}

fn is_full_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|digit| digit.is_ascii_hexdigit())
}

/// `Oid::from_str` takes the start of an id too, and fills it up with zeros.
pub(crate) fn full_id(id: &str) -> Result<Oid, Problem> {
    Some(id)
        .filter(|id| is_full_id(id))
        .and_then(|id| Oid::from_str(id).ok())
        .ok_or_else(|| Problem::new(format!("`{id}` is not a full object id.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> (tempfile::TempDir, git2::Repository) {
        let folder = tempfile::tempdir().unwrap();
        let repository = git2::Repository::init_bare(folder.path()).unwrap();
        (folder, repository)
    }

    fn tree(repository: &git2::Repository, entries: &[(&str, Oid, i32)]) -> Oid {
        let mut builder = repository.treebuilder(None).unwrap();
        for (name, id, mode) in entries {
            builder.insert(name, *id, *mode).unwrap();
        }
        builder.write().unwrap()
    }

    fn write(
        path: &Path,
        tree: Oid,
        bounds: &Bounds,
    ) -> (tempfile::TempDir, Result<WrittenTree, Problem>) {
        let folder = tempfile::tempdir().unwrap();
        let written = write_within(path, &tree.to_string(), folder.path(), bounds);
        (folder, written)
    }

    #[test]
    fn a_tree_over_a_bound_is_refused_before_anything_is_written() {
        let (path, repository) = repository();
        let large = repository.blob(&[b'x'; 100]).unwrap();
        let small = repository.blob(b"x").unwrap();
        let tree = tree(
            &repository,
            &[
                ("a", large, 0o100_644),
                ("b", large, 0o100_644),
                ("c", small, 0o100_644),
            ],
        );
        let bounds = |bytes, entries, file_bytes| Bounds {
            bytes,
            entries,
            file_bytes,
        };
        let (_folder, written) = write(path.path(), tree, &bounds(201, 3, 100));
        assert_eq!(
            written.unwrap(),
            WrittenTree {
                files: 3,
                skipped: 0
            }
        );

        let (_folder, written) = write(path.path(), tree, &bounds(1, 3, 99));
        assert_eq!(
            written.unwrap(),
            WrittenTree {
                files: 1,
                skipped: 2
            },
            "a file that is skipped does not count towards the total"
        );

        for (bounds, words) in [
            (bounds(200, 3, 100), "its files are more than"),
            (bounds(201, 2, 100), "it has more than 2 files"),
        ] {
            let (folder, written) = write(path.path(), tree, &bounds);
            let problem = written.unwrap_err();
            assert!(problem.message().contains(words), "{problem}");
            assert!(fs::read_dir(folder.path()).unwrap().next().is_none());
        }
    }

    #[test]
    fn a_small_tree_that_unfolds_without_end_is_refused() {
        let (path, repository) = repository();
        let file = repository.blob(b"x").unwrap();
        let mut last = tree(&repository, &[("f", file, 0o100_644)]);
        for _ in 0..30 {
            last = tree(
                &repository,
                &[("a", last, 0o040_000), ("b", last, 0o040_000)],
            );
        }
        let (_folder, written) = write(path.path(), last, &BOUNDS);
        assert!(written.unwrap_err().message().contains("too large to copy"));
    }

    #[test]
    fn what_is_too_deep_is_skipped() {
        let (path, repository) = repository();
        let file = repository.blob(b"x").unwrap();
        let mut last = tree(&repository, &[("f", file, 0o100_644)]);
        for _ in 0..MAX_DEPTH + 5 {
            last = tree(
                &repository,
                &[("d", last, 0o040_000), ("f", file, 0o100_644)],
            );
        }
        let (_folder, written) = write(path.path(), last, &BOUNDS);
        assert_eq!(
            written.unwrap(),
            WrittenTree {
                files: MAX_DEPTH,
                skipped: 1
            }
        );
    }

    #[test]
    fn windows_names_only_what_is_one_name_of_its_own() {
        for name in [
            "a",
            "...a",
            "console",
            "COM",
            "COM10",
            "LPT1x",
            ".gitignore",
        ] {
            assert!(windows_can_name(name), "{name}");
        }
        for name in [
            "..\\out",
            "a\\b",
            "a:b",
            "C:",
            "...",
            "a.",
            "a ",
            "a?",
            "a\u{1}",
            "CON",
            "con.txt",
            "con.txt.x",
            "Nul ",
            "COM1",
            "lpt9.log",
            "CONOUT$",
        ] {
            assert!(!windows_can_name(name), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_that_lead_through_each_other_end() {
        let (path, repository) = repository();
        let file = repository.blob(b"x").unwrap();
        let mut entries = vec![("l0".to_owned(), file)];
        for number in 1..60 {
            let before = format!("l{}", number - 1);
            entries.push((
                format!("l{number}"),
                repository.blob(before.as_bytes()).unwrap(),
            ));
        }
        let entries: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(at, (name, id))| {
                let mode = if at == 0 { 0o100_644 } else { 0o120_000 };
                (name.as_str(), *id, mode)
            })
            .collect();
        let (_folder, written) = write(path.path(), tree(&repository, &entries), &BOUNDS);
        // macOS resolves no longer a chain than 33 links, and the rest are
        // taken out as leading nowhere.
        let longest = if cfg!(target_os = "macos") {
            33
        } else {
            MAX_HOPS
        };
        assert_eq!(written.unwrap().files, 1 + longest);
    }
}
