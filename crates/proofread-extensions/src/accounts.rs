//! Host-managed forge accounts.
//!
//! Proofread, not a plugin, owns the connection to a forge account. The
//! reviewer gives Proofread an access token once; it is kept here, and the host
//! attaches it to the requests it makes on a provider's behalf. A provider
//! asks for data and receives only the response, so the token is never an
//! argument, return value, or global a plugin's script can read.
//!
//! # Where the token lives
//!
//! One file per provider under `<data home>/accounts/`, created readable and
//! writable by the current user only (mode `0600` on Unix; Windows keeps it in
//! the user's own profile directory, protected by that directory's access
//! rules). It is plain text on disk: this is a deliberate, documented stand-in
//! for the operating system's credential store, which a later change can
//! replace behind this one type without touching a provider. The token is never
//! written to the workspace state file or to a log, and [`Secret`] prints as
//! redacted.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Said when the host has no per-user data directory to keep a token in.
const NO_DIRECTORY: &str = "The account cannot be kept: this computer names no per-user data folder, \
and Proofread will not store an access token anywhere else.";

/// The longest access token the host accepts.
const MAX_TOKEN_LEN: usize = 512;

/// An access token. It cannot be printed by accident.
#[derive(Clone)]
pub(crate) struct Secret(String);

impl Secret {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The token, for the one place that attaches it to a request.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(redacted)")
    }
}

/// The accounts the reviewer connected, keyed by provider id.
#[derive(Clone, Debug)]
pub(crate) struct AccountStore {
    directory: Option<PathBuf>,
}

impl AccountStore {
    /// Keeps accounts under `data_home`, the application's own data directory.
    #[cfg(test)]
    pub(crate) fn at(data_home: &Path) -> Self {
        Self::in_data_home(Some(data_home))
    }

    /// Keeps accounts under the data directory when the host has one. Without
    /// it nothing can be kept: no token is read and connecting says why.
    pub(crate) fn in_data_home(data_home: Option<&Path>) -> Self {
        Self {
            directory: data_home.map(|home| home.join("accounts")),
        }
    }

    fn file(&self, provider: &str) -> Option<PathBuf> {
        let name: String = provider
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        Some(self.directory.as_ref()?.join(format!("{name}.token")))
    }

    /// The connected account's token, when there is one.
    pub(crate) fn token(&self, provider: &str) -> Option<Secret> {
        let text = fs::read_to_string(self.file(provider)?).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| Secret::new(text))
    }

    /// Whether an account is connected for `provider`.
    pub(crate) fn is_connected(&self, provider: &str) -> bool {
        self.token(provider).is_some()
    }

    /// Keeps `token` as the account for `provider`.
    pub(crate) fn connect(&self, provider: &str, token: &str) -> Result<(), String> {
        let token = token.trim();
        if token.is_empty() {
            return Err("Enter an access token to connect an account.".to_owned());
        }
        if token.chars().count() > MAX_TOKEN_LEN
            || token
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err("That does not look like an access token.".to_owned());
        }
        let (Some(directory), Some(file)) = (&self.directory, self.file(provider)) else {
            return Err(NO_DIRECTORY.to_owned());
        };
        fs::create_dir_all(directory)
            .and_then(|()| write_private(&file, token))
            .map_err(|error| format!("The account could not be kept: {error}"))
    }

    /// Forgets the account for `provider`.
    pub(crate) fn disconnect(&self, provider: &str) -> Result<(), String> {
        let Some(file) = self.file(provider) else {
            return Ok(());
        };
        match fs::remove_file(file) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("The account could not be removed: {error}")),
        }
    }
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // Written beside the target and renamed into place, so a reader never sees
    // a half-written token and the file is never wider than 0600.
    let staging = path.with_extension("token.new");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&staging)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(staging, path)
}

/// Windows (and any other non-Unix target) has no mode bits to narrow. The file
/// is kept under the per-user `%LOCALAPPDATA%` tree, whose default access list
/// admits only that user, the system and administrators, and is written beside
/// the target and renamed into place like the Unix path.
#[cfg(not(unix))]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let staging = path.with_extension("token.new");
    fs::write(&staging, text)?;
    fs::rename(staging, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_token_is_kept_privately_and_can_be_forgotten() {
        let directory = std::env::temp_dir().join(format!(
            "proofread-accounts-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = fs::remove_dir_all(&directory);
        let store = AccountStore::at(&directory);
        assert!(!store.is_connected("github"));

        store.connect("github", "  ghp_example  ").unwrap();
        assert_eq!(store.token("github").unwrap().expose(), "ghp_example");
        assert!(store.token("other").is_none(), "accounts are per provider");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(store.file("github").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "only the current user may read it");
        }

        store.disconnect("github").unwrap();
        assert!(!store.is_connected("github"));
        store.disconnect("github").unwrap();
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_token_that_cannot_be_one_is_refused_before_anything_is_kept() {
        let directory = std::env::temp_dir().join(format!(
            "proofread-accounts-{}-{}",
            std::process::id(),
            line!()
        ));
        let store = AccountStore::at(&directory);
        assert!(store.connect("github", "   ").is_err());
        assert!(store.connect("github", "two words").is_err());
        assert!(!directory.exists(), "a refused token leaves no file behind");
    }

    #[test]
    fn without_a_data_directory_no_token_is_kept_anywhere() {
        let store = AccountStore::in_data_home(None);
        let error = store.connect("github", "ghp_example").unwrap_err();
        assert!(error.contains("per-user data folder"), "{error}");
        assert!(!store.is_connected("github"));
        assert!(store.disconnect("github").is_ok());
    }

    #[test]
    fn a_secret_never_prints() {
        let secret = Secret::new("ghp_hidden");
        assert!(!format!("{secret:?}").contains("hidden"));
    }
}
