//! The remotes a repository names, read without changing it.
//!
//! A handoff has to identify a local repository to someone who cannot see the
//! reviewer's device, and a path is private to it. The remotes are what lets a
//! recipient find the same repository. They are read from the repository's
//! configuration only: nothing is fetched, nothing is written, and the address
//! of a remote is returned with any credential removed.

use std::path::Path;

use crate::open::open_repository;

/// One remote of a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteAddress {
    /// The remote's name, such as `origin`.
    pub name: String,
    /// Its address, without any user name or password.
    pub url: String,
}

/// The remotes of the repository at `path`, in name order. A repository that
/// cannot be read, or that has none, has none.
pub fn read_remotes(path: &Path) -> Vec<RemoteAddress> {
    let Ok(repository) = open_repository(path) else {
        return Vec::new();
    };
    let Ok(names) = repository.remotes() else {
        return Vec::new();
    };
    let mut remotes: Vec<RemoteAddress> = names
        .iter()
        .flatten()
        .flatten()
        .filter_map(|name| {
            let remote = repository.find_remote(name).ok()?;
            let url = remote.url().ok()?;
            Some(RemoteAddress {
                name: name.to_owned(),
                url: without_credentials(url),
            })
        })
        .collect();
    remotes.sort_by(|a, b| a.name.cmp(&b.name));
    remotes
}

/// `url` without the user name and password of a `scheme://user:password@host`
/// address. An address with no such part, including `git@host:path`, is
/// returned as it is.
pub fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    match authority.rfind('@') {
        Some(at) => format!("{scheme}://{}{tail}", &authority[at + 1..]),
        None => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_removed_from_an_address() {
        assert_eq!(
            without_credentials("https://user:secret@example.com/o/r.git"),
            "https://example.com/o/r.git"
        );
        assert_eq!(
            without_credentials("https://ghp_token@github.com/o/r"),
            "https://github.com/o/r"
        );
        assert_eq!(
            without_credentials("https://example.com/o/r@v1"),
            "https://example.com/o/r@v1",
            "an at sign after the host is part of the path"
        );
        assert_eq!(
            without_credentials("git@github.com:o/r.git"),
            "git@github.com:o/r.git"
        );
        assert_eq!(without_credentials("/srv/git/r"), "/srv/git/r");
    }

    #[test]
    fn remotes_are_read_in_name_order_without_changing_the_repository() {
        let directory = tempfile::tempdir().unwrap();
        let repository = git2::Repository::init(directory.path()).unwrap();
        repository
            .remote("upstream", "https://example.com/up/r.git")
            .unwrap();
        repository
            .remote("origin", "https://me:pw@example.com/me/r.git")
            .unwrap();
        let config = std::fs::read(directory.path().join(".git/config")).unwrap();
        let remotes = read_remotes(directory.path());
        assert_eq!(
            remotes,
            [
                RemoteAddress {
                    name: "origin".to_owned(),
                    url: "https://example.com/me/r.git".to_owned()
                },
                RemoteAddress {
                    name: "upstream".to_owned(),
                    url: "https://example.com/up/r.git".to_owned()
                },
            ]
        );
        assert_eq!(
            std::fs::read(directory.path().join(".git/config")).unwrap(),
            config,
            "reading the remotes writes nothing"
        );
        assert!(read_remotes(&directory.path().join("missing")).is_empty());
    }
}
