//! Proofread's desktop entry point.
//!
//! Process bootstrap lives in the application crate: assets, quit mode, the
//! native window, and the close-to-quit lifecycle. The command line takes one
//! optional repository folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: proofread [repository]";

fn main() {
    let repository = match repository_argument(std::env::args_os().skip(1)) {
        Ok(repository) => repository,
        Err(()) => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let repository = repository.map(|path| absolute(&path));
    proofread::application().run(move |cx| proofread::launch(repository, cx));
}

/// The one optional folder the command line names, or `Err` for anything else:
/// a second argument, or one that looks like an option.
fn repository_argument(
    mut arguments: impl Iterator<Item = OsString>,
) -> Result<Option<PathBuf>, ()> {
    let Some(first) = arguments.next() else {
        return Ok(None);
    };
    if arguments.next().is_some() || first.to_string_lossy().starts_with('-') {
        return Err(());
    }
    Ok(Some(PathBuf::from(first)))
}

/// `path` read against the folder Proofread was started in, so `.` and a
/// relative path name the folder the reviewer meant.
fn absolute(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Option<PathBuf>, ()> {
        repository_argument(arguments.iter().map(OsString::from))
    }

    #[test]
    fn the_command_line_takes_one_optional_folder() {
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&["."]), Ok(Some(PathBuf::from("."))));
        assert_eq!(parse(&["../repo"]), Ok(Some(PathBuf::from("../repo"))));
    }

    #[test]
    fn anything_else_is_refused() {
        assert_eq!(parse(&["a", "b"]), Err(()));
        assert_eq!(parse(&["--help"]), Err(()));
        assert_eq!(parse(&["-v"]), Err(()));
    }

    #[test]
    fn a_relative_folder_is_read_against_the_working_folder() {
        let here = std::env::current_dir().expect("the working folder");
        let here = here.canonicalize().unwrap_or(here);
        assert_eq!(absolute(Path::new(".")), here);
        assert!(absolute(Path::new("not-there")).is_absolute());
    }
}
