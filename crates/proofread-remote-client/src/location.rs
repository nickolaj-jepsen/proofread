//! Where a repository on another host is: `ssh://<alias>/<path>`, or
//! `<alias>:/<path>` on the command line.

use std::fmt;
use std::path::{Path, PathBuf};

/// A host exactly as the reviewer types it to `ssh`, resolved by their ssh
/// configuration. It is handed to `ssh` after `--`, and only ever as one
/// argument, so it never reaches a shell.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Alias(String);

impl Alias {
    /// `text` as an alias: letters, digits and `.`, `_`, `-`, `@`, not
    /// starting with `-` (which `ssh` would read as an option).
    pub fn new(text: &str) -> Result<Self, AddressProblem> {
        if text.is_empty() {
            return Err(AddressProblem::NoHost);
        }
        if text.starts_with('-') {
            return Err(AddressProblem::HostLooksLikeOption(text.to_owned()));
        }
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@');
        if !text.chars().all(allowed) {
            return Err(AddressProblem::HostCharacters(text.to_owned()));
        }
        Ok(Self(text.to_owned()))
    }

    /// The alias as typed.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Alias {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A repository on another host: the host's alias and the absolute path of the
/// repository there. The path is data: it travels inside the protocol, never
/// on a command line, so any character in it is kept as it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemoteLocation {
    alias: Alias,
    path: PathBuf,
}

impl RemoteLocation {
    /// A location from its parts; the path must be absolute.
    pub fn new(alias: Alias, path: impl Into<PathBuf>) -> Result<Self, AddressProblem> {
        let path = path.into();
        let text = path.as_os_str();
        if text.is_empty() {
            return Err(AddressProblem::NoPath);
        }
        if !path.is_absolute() {
            return Err(AddressProblem::RelativePath(path.display().to_string()));
        }
        Ok(Self { alias, path })
    }

    /// Read `text` as a remote address, when it is written as one.
    ///
    /// `None` when `text` is not in either remote form. `ssh://<alias>/<path>`
    /// is always one. `<alias>:<path>` is one whenever the part before the
    /// first `:` could be a host (no `/` in it); the command line decides
    /// first whether a local path of that name exists.
    pub fn parse(text: &str) -> Option<Result<Self, AddressProblem>> {
        if let Some(rest) = text.strip_prefix("ssh://") {
            let (host, path) = match rest.find('/') {
                Some(slash) => rest.split_at(slash),
                None => (rest, ""),
            };
            return Some(Alias::new(host).and_then(|alias| Self::new(alias, path)));
        }
        let (host, path) = text.split_once(':')?;
        if host.is_empty() || host.contains('/') {
            return None;
        }
        Some(Alias::new(host).and_then(|alias| Self::new(alias, path)))
    }

    /// The host's alias.
    pub fn alias(&self) -> &Alias {
        &self.alias
    }

    /// The repository's path on that host.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Display for RemoteLocation {
    /// `ssh://<alias><path>`: the path is absolute, so it brings its own `/`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ssh://{}{}", self.alias, self.path.display())
    }
}

/// Why a remote address cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddressProblem {
    /// No host before the path.
    NoHost,
    /// A host starting with `-`.
    HostLooksLikeOption(String),
    /// A host with characters an ssh alias does not have.
    HostCharacters(String),
    /// No path after the host.
    NoPath,
    /// A path that is not absolute.
    RelativePath(String),
}

impl fmt::Display for AddressProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHost => formatter.write_str("the address names no host"),
            Self::HostLooksLikeOption(host) => {
                write!(formatter, "the host `{host}` starts with `-`")
            }
            Self::HostCharacters(host) => write!(
                formatter,
                "the host `{host}` may hold only letters, digits, `.`, `_`, `-` and `@`"
            ),
            Self::NoPath => formatter.write_str("the address names no repository path"),
            Self::RelativePath(path) => {
                write!(formatter, "the repository path `{path}` is not absolute")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<Result<RemoteLocation, AddressProblem>> {
        RemoteLocation::parse(text)
    }

    fn remote(text: &str) -> (String, String) {
        let location = parse(text)
            .unwrap_or_else(|| panic!("{text} is a remote address"))
            .unwrap_or_else(|problem| panic!("{text} is usable: {problem}"));
        (
            location.alias().to_string(),
            location.path().display().to_string(),
        )
    }

    #[test]
    fn both_forms_name_a_host_and_an_absolute_path() {
        assert_eq!(remote("ssh://a/p"), ("a".into(), "/p".into()));
        assert_eq!(remote("a:/p"), ("a".into(), "/p".into()));
        assert_eq!(
            remote("ssh://dev.ao/srv/repo"),
            ("dev.ao".into(), "/srv/repo".into())
        );
        assert_eq!(
            remote("me@dev.ao:/srv/repo"),
            ("me@dev.ao".into(), "/srv/repo".into())
        );
        let location = parse("ssh://a/p").expect("remote").expect("usable");
        assert_eq!(location.to_string(), "ssh://a/p");
    }

    #[test]
    fn a_local_path_is_not_a_remote_address() {
        assert!(parse("/srv/repo").is_none());
        assert!(parse("relative/repo").is_none());
        assert!(parse("./a:/p").is_none());
        assert!(parse("dir/a:b").is_none());
    }

    #[test]
    fn a_host_starting_with_a_dash_is_refused() {
        assert_eq!(
            parse("-oProxyCommand=touch:/p"),
            Some(Err(AddressProblem::HostLooksLikeOption(
                "-oProxyCommand=touch".into()
            )))
        );
        assert!(matches!(
            parse("ssh://-oProxyCommand=x/p"),
            Some(Err(AddressProblem::HostLooksLikeOption(_)))
        ));
        assert!(matches!(
            parse("ssh://a b/p"),
            Some(Err(AddressProblem::HostCharacters(_)))
        ));
        assert_eq!(parse("ssh:///p"), Some(Err(AddressProblem::NoHost)));
    }

    #[test]
    fn an_empty_or_relative_path_is_refused() {
        assert_eq!(parse("ssh://a"), Some(Err(AddressProblem::NoPath)));
        assert_eq!(parse("a:"), Some(Err(AddressProblem::NoPath)));
        assert_eq!(
            parse("a:repo"),
            Some(Err(AddressProblem::RelativePath("repo".into())))
        );
        assert_eq!(
            parse("a:~/repo"),
            Some(Err(AddressProblem::RelativePath("~/repo".into())))
        );
    }

    #[test]
    fn shell_characters_in_a_path_are_kept_as_data() {
        for path in [
            "/r;touch x",
            "/r$(touch x)",
            "/r'q\"",
            "/r\\b",
            "/r `x` & | > <",
        ] {
            assert_eq!(remote(&format!("ssh://a{path}")).1, path);
            assert_eq!(remote(&format!("a:{path}")).1, path);
        }
    }
}
