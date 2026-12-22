//! Reading the copy of a revision. It was written by whoever wrote the branch,
//! so nothing in it is followed out of it and everything is bounded.

use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const ENTRY_LIMIT: usize = 500_000;
const DEPTH_LIMIT: usize = 40;

/// The files whose names are wanted, by their paths below `root` and those
/// nearest it first. Folders of installed and built files are passed over.
pub(crate) fn find(root: &Path, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = VecDeque::from([(root.to_owned(), String::new(), 0)]);
    let mut left = ENTRY_LIMIT;
    while let Some((folder, path, depth)) = folders.pop_front() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        let mut entries: Vec<_> = entries
            .take(left)
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let kind = entry.file_type().ok()?;
                Some((entry.file_name().into_string().ok()?, kind))
            })
            .collect();
        left -= entries.len();
        entries.sort_by(|one, other| one.0.cmp(&other.0));
        for (name, kind) in entries {
            let below = join(&path, &name);
            if kind.is_dir() {
                let passed_over = matches!(
                    name.as_str(),
                    ".git" | "node_modules" | "target" | ".venv" | "__pycache__"
                );
                if !passed_over && depth < DEPTH_LIMIT {
                    folders.push_back((folder.join(&name), below, depth + 1));
                }
            } else if kind.is_file() && wanted(&name) {
                found.push(below);
            }
        }
    }
    found
}

pub(crate) fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

pub(crate) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Whether `path` is `folder` or below it; the empty name is the root.
pub(crate) fn is_below(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The text of a file that `find` found, unless it is larger than this.
pub(crate) fn text(path: &Path, limit: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

/// The path without `.` and `..`, by its names alone.
pub(crate) fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_nearest_the_root_come_first_and_installed_ones_not_at_all() {
        let folder = tempfile::tempdir().unwrap();
        for path in [
            "b/c/x.rs",
            "z.rs",
            "target/x.rs",
            "b/node_modules/x.rs",
            "b/a.rs",
            "b/a.md",
        ] {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("/", folder.path().join("everything")).unwrap();

        assert_eq!(
            find(folder.path(), |name| name.ends_with(".rs")),
            ["z.rs", "b/a.rs", "b/c/x.rs"]
        );
    }

    #[test]
    fn a_path_is_made_plain_by_its_names() {
        assert_eq!(plain(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
        assert_eq!(plain(Path::new("/a/../../etc")), Path::new("/etc"));
    }

    #[test]
    fn a_folder_with_a_longer_name_is_another_one() {
        assert!(is_below("a/b", "a"));
        assert!(is_below("a", "a"));
        assert!(is_below("ab", ""));
        assert!(!is_below("ab/c", "a"));
    }

    #[test]
    fn a_large_file_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("x");
        fs::write(&file, "12345").unwrap();

        assert_eq!(text(&file, 5).as_deref(), Some("12345"));
        assert_eq!(text(&file, 4), None);
    }
}
