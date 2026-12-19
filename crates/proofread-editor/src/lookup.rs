use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// A name is looked for in the directories of `path`, and a full path is taken
/// as it is. An entry of `path` that is no full path is skipped: it would be
/// another directory for each place that Proofread is started from, and one of
/// those may be the checkout.
pub fn find_program(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let given = Path::new(program);
    if given.is_absolute() {
        return is_program(given).then(|| given.to_path_buf());
    }
    if program.is_empty() || program.contains('/') {
        return None;
    }
    std::env::split_paths(path?)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(program))
        .find(|found| is_program(found))
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file()
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    pub(crate) struct Programs(tempfile::TempDir);

    impl Programs {
        pub(crate) fn holding(names: &[&str]) -> Self {
            let directory = tempfile::TempDir::new().expect("a temporary directory");
            for name in names {
                let file = directory.path().join(name);
                std::fs::write(&file, "#!/bin/sh\n").expect("a program");
                std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755))
                    .expect("make it executable");
            }
            Self(directory)
        }

        pub(crate) fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }
    }

    pub(crate) fn path_of(directories: &[&Programs]) -> OsString {
        std::env::join_paths(directories.iter().map(|it| it.0.path())).expect("a PATH")
    }

    #[test]
    fn the_first_program_on_the_path_is_found() {
        let (one, two) = (Programs::holding(&["a"]), Programs::holding(&["a", "b"]));
        let path = path_of(&[&one, &two]);
        assert_eq!(find_program("a", Some(&path)), Some(one.path("a")));
        assert_eq!(find_program("b", Some(&path)), Some(two.path("b")));
        assert_eq!(find_program("c", Some(&path)), None);
        assert_eq!(find_program("a", None), None);
        let whole = two.path("b");
        assert_eq!(
            find_program(whole.to_str().expect("text"), None),
            Some(whole)
        );
    }

    #[test]
    fn what_is_no_program_is_not_found() {
        let programs = Programs::holding(&["a"]);
        std::fs::write(programs.path("text"), "").expect("a file");
        std::fs::create_dir(programs.path("folder")).expect("a folder");
        let path = path_of(&[&programs]);
        for name in ["text", "folder", "", "./a", "../a"] {
            assert_eq!(find_program(name, Some(&path)), None, "{name}");
        }
    }

    #[test]
    fn a_relative_entry_of_the_path_is_skipped() {
        // Tests run in the crate's directory.
        assert!(Path::new("src").is_dir());
        let programs = Programs::holding(&["a"]);
        let mut path = OsString::from(".:src::");
        path.push(path_of(&[&programs]));
        assert_eq!(find_program("a", Some(&path)), Some(programs.path("a")));
        assert_eq!(find_program("a", Some(OsStr::new(".:"))), None);
    }
}
