// A release build opens no console beside its window on Windows. What it says
// of a wrong command line is then seen only where its output is sent on.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(unix)]
mod running;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use proofread::{RemoteLocation, RepositoryLocation};

const USAGE: &str = "usage: proofread [--new-window] [repository | ssh://host/path | host:/path]";

fn main() {
    let (new_window, repository) = match arguments(std::env::args_os().skip(1)) {
        Ok(arguments) => arguments,
        Err(()) => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let repository = match repository.map(|argument| location(&argument, Path::exists)) {
        None => None,
        Some(Ok(location)) => Some(location),
        Some(Err(problem)) => {
            eprintln!("proofread: {problem}");
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    #[cfg(unix)]
    let arrivals = match arrivals(new_window, repository.as_ref()) {
        Start::Here(arrivals) => arrivals,
        Start::HandedOver => return,
    };
    #[cfg(not(unix))]
    let arrivals = {
        let _ = new_window;
        None
    };
    proofread::application().run(move |cx| {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        proofread::probe_notice_service(notice_service, cx);
        proofread::launch(repository, arrivals, cx);
    });
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn notice_service() -> Result<proofread::NoticeService, String> {
    let takes = notify_rust::get_capabilities()
        .map_err(|_| "no notification service answers on this desktop".to_owned())?;
    Ok(proofread::NoticeService {
        reads_markup: takes.iter().any(|it| it == "body-markup"),
    })
}

#[cfg(unix)]
enum Start {
    Here(Option<proofread::Arrivals>),
    HandedOver,
}

#[cfg(unix)]
fn arrivals(new_window: bool, repository: Option<&RepositoryLocation>) -> Start {
    let state = proofread::StateStore::from_environment();
    let Some(directory) = state.as_ref().and_then(|state| state.path().parent()) else {
        return Start::Here(None);
    };
    match running::claim(directory) {
        Some(running) => {
            let (sender, arrivals) = proofread::arrivals();
            Start::Here(running.listen(sender).ok().map(|()| arrivals))
        }
        None if !new_window && running::hand_over(directory, repository) => Start::HandedOver,
        None => Start::Here(None),
    }
}

/// Whether a window of its own is asked for, and the repository.
fn arguments(arguments: impl Iterator<Item = OsString>) -> Result<(bool, Option<OsString>), ()> {
    let mut new_window = false;
    let mut repository = None;
    for argument in arguments {
        if argument == "--new-window" {
            new_window = true;
        } else if repository.is_some() || argument.to_string_lossy().starts_with('-') {
            return Err(());
        } else {
            repository = Some(argument);
        }
    }
    Ok((new_window, repository))
}

fn location(
    argument: &OsString,
    exists: impl Fn(&Path) -> bool,
) -> Result<RepositoryLocation, String> {
    if let Some(text) = argument.to_str()
        && (text.starts_with("ssh://") || !exists(Path::new(text)))
        && let Some(remote) = RemoteLocation::parse(text)
    {
        return remote
            .map(RepositoryLocation::Remote)
            .map_err(|problem| format!("{text} is not a usable remote address: {problem}."));
    }
    Ok(RepositoryLocation::Local(absolute(Path::new(argument))))
}

fn absolute(path: &Path) -> PathBuf {
    // Not as Windows itself answers: the path is shown, and kept for next time.
    dunce::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(given: &[&str]) -> Result<Option<OsString>, ()> {
        arguments(given.iter().map(OsString::from)).map(|(_, repository)| repository)
    }

    #[test]
    fn a_window_of_its_own_is_asked_for_on_either_side_of_the_folder() {
        let repo = Some(OsString::from("repo"));
        let read = |given: &[&str]| arguments(given.iter().map(OsString::from));
        assert_eq!(read(&["repo"]), Ok((false, repo.clone())));
        assert_eq!(read(&["--new-window", "repo"]), Ok((true, repo.clone())));
        assert_eq!(read(&["repo", "--new-window"]), Ok((true, repo)));
        assert_eq!(read(&["--new-window"]), Ok((true, None)));
    }

    #[test]
    fn the_command_line_takes_one_optional_folder() {
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&["."]), Ok(Some(OsString::from("."))));
        assert_eq!(parse(&["../repo"]), Ok(Some(OsString::from("../repo"))));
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
        let here = dunce::canonicalize(&here).unwrap_or(here);
        assert_eq!(absolute(Path::new(".")), here);
        assert!(absolute(Path::new("not-there")).is_absolute());
    }

    fn remote(argument: &str, exists: impl Fn(&Path) -> bool) -> Option<String> {
        match location(&OsString::from(argument), exists).expect("a usable argument") {
            RepositoryLocation::Remote(remote) => Some(remote.to_string()),
            RepositoryLocation::Local(_) => None,
        }
    }

    #[test]
    fn a_remote_address_is_recognised_before_the_local_disk() {
        let nothing = |_: &Path| false;
        assert_eq!(remote("ssh://a/p", nothing).as_deref(), Some("ssh://a/p"));
        assert_eq!(remote("ab:/p", nothing).as_deref(), Some("ssh://ab/p"));
        assert_eq!(remote("ssh://a/p", |_| true).as_deref(), Some("ssh://a/p"));
        assert!(location(&OsString::from("ssh://-oProxyCommand=x/p"), nothing).is_err());
        assert!(location(&OsString::from("ab:repo"), nothing).is_err());
    }

    // Windows has no folder named `a:`.
    #[cfg(unix)]
    #[test]
    fn a_local_path_holding_a_colon_that_exists_stays_local() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        std::fs::create_dir_all(dir.path().join("a:/p")).expect("make the folder");
        let inside = |path: &Path| dir.path().join(path).exists();
        assert_eq!(remote("a:/p", inside), None);
        assert_eq!(remote("b:/p", inside).as_deref(), Some("ssh://b/p"));
    }
}
