use std::ffi::OsString;
use std::path::{Path, PathBuf};

use proofread::{RemoteLocation, RepositoryLocation};

const USAGE: &str = "usage: proofread [repository | ssh://host/path | host:/path]";

fn main() {
    let repository = match repository_argument(std::env::args_os().skip(1)) {
        Ok(repository) => repository,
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
    proofread::application().run(move |cx| {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        proofread::probe_notice_service(notice_service, cx);
        proofread::launch(repository, cx);
    });
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn notice_service() -> Result<proofread::NoticeService, String> {
    let takes = notify_rust::get_capabilities()
        .map_err(|_| "No notification service answers on this desktop.".to_owned())?;
    Ok(proofread::NoticeService {
        reads_markup: takes.iter().any(|it| it == "body-markup"),
    })
}

fn repository_argument(
    mut arguments: impl Iterator<Item = OsString>,
) -> Result<Option<OsString>, ()> {
    let Some(first) = arguments.next() else {
        return Ok(None);
    };
    if arguments.next().is_some() || first.to_string_lossy().starts_with('-') {
        return Err(());
    }
    Ok(Some(first))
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
    path.canonicalize()
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Option<OsString>, ()> {
        repository_argument(arguments.iter().map(OsString::from))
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
        let here = here.canonicalize().unwrap_or(here);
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
        assert_eq!(remote("a:/p", nothing).as_deref(), Some("ssh://a/p"));
        assert_eq!(remote("ssh://a/p", |_| true).as_deref(), Some("ssh://a/p"));
        assert!(location(&OsString::from("ssh://-oProxyCommand=x/p"), nothing).is_err());
        assert!(location(&OsString::from("a:repo"), nothing).is_err());
    }

    #[test]
    fn a_local_path_holding_a_colon_that_exists_stays_local() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        std::fs::create_dir_all(dir.path().join("a:/p")).expect("make the folder");
        let inside = |path: &Path| dir.path().join(path).exists();
        assert_eq!(remote("a:/p", inside), None);
        assert_eq!(remote("b:/p", inside).as_deref(), Some("ssh://b/p"));
    }
}
