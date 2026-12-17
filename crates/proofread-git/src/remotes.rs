use std::path::Path;

use crate::open::open_repository;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteAddress {
    pub name: String,
    pub url: String,
}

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

pub fn web_address(url: &str) -> Option<String> {
    let url = without_credentials(url.trim());
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest.to_owned()),
        None => {
            let (host, path) = url.split_once(':')?;
            let host = host.rsplit('@').next()?;
            if host.contains('/') || path.starts_with('/') || host.is_empty() {
                return None;
            }
            ("ssh".to_owned(), format!("{host}/{path}"))
        }
    };
    let (authority, path) = rest.split_once('/')?;
    let authority = authority.rsplit('@').next()?;
    // Only a web remote keeps its port: an SSH or Git port is not the web's.
    let host = match scheme.as_str() {
        "http" | "https" => authority,
        _ => authority.split(':').next()?,
    };
    let path = path.split(['?', '#']).next()?.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut segments = path.split('/');
    let (owner, name) = (segments.next()?, segments.next()?);
    let plain = |text: &str| {
        !text.is_empty() && !text.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    };
    if segments.next().is_some()
        || !plain(host)
        || !plain(owner)
        || !plain(name)
        || host.starts_with('.')
        || owner == ".."
        || name == ".."
    {
        return None;
    }
    Some(format!(
        "https://{}/{owner}/{name}",
        host.to_ascii_lowercase()
    ))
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

    #[test]
    fn a_remote_becomes_the_repository_web_address_without_a_credential() {
        for (remote, expected) in [
            (
                "https://user:secret@github.com/owner/repo.git",
                Some("https://github.com/owner/repo"),
            ),
            (
                "https://github.com/owner/repo/",
                Some("https://github.com/owner/repo"),
            ),
            (
                "git@github.com:owner/repo.git",
                Some("https://github.com/owner/repo"),
            ),
            (
                "ssh://git@GitHub.com:2222/owner/repo.git",
                Some("https://github.com/owner/repo"),
            ),
            (
                "https://forge.example.test:8443/acme/widgets",
                Some("https://forge.example.test:8443/acme/widgets"),
            ),
            ("/srv/git/repo.git", None),
            ("../repo", None),
            ("https://github.com/owner", None),
            ("https://github.com/owner/repo/extra", None),
            ("github.com", None),
        ] {
            assert_eq!(web_address(remote).as_deref(), expected, "{remote}");
        }
        let address = web_address("https://user:secret@github.com/o/r.git").unwrap();
        assert!(!address.contains("secret") && !address.contains("user"));
    }
}
