//! Host-managed forge accounts.
//!
//! Proofread, not a plugin, owns the connection to a forge account. The
//! reviewer gives Proofread an access token once; it is kept here, and the host
//! attaches it to the requests it makes on a provider's behalf. A provider
//! asks for data and receives only the response, so the token is never an
//! argument, return value, or global a plugin's script can read.
//!
//! # Where the token is sent
//!
//! A token is bound to the origin (scheme, host and port) of the API address
//! the provider used when the reviewer connected it, and is attached only to a
//! request to that same origin. A provider id is not enough: a plugin that
//! declares the id of a connected provider with an address of its own gets no
//! token, and neither does a provider whose address changed since. The address
//! must also be `https`, except on this computer's own loopback host
//! (`127.0.0.1`, `::1`, `localhost`), where a test or local instance answers.
//!
//! # Where the token lives
//!
//! One file per provider under `<data home>/accounts/`, named after the
//! provider id (`<id>.token`), which may hold only lowercase letters, digits, `.`, `-` and `_` and is not a Windows
//! device name (`con`, `com1`, even as `con.x`)
//! (characters a file name keeps as they are, whatever its case rules), so two providers never share a file. The file is two lines:
//! the origin the token is bound to, then the token. A file from before the
//! origin was recorded holds only the token; it is not sent anywhere, and the
//! reviewer connects again. The file is created readable and writable by the
//! current user only (mode `0600` on Unix, in a `0700` directory; Windows keeps
//! it in the user's own profile directory, protected by that directory's access
//! rules), written beside its place and renamed into it. It is plain text on
//! disk: this is a deliberate, documented stand-in for the operating system's
//! credential store, which a later change can replace behind this one type
//! without touching a provider. The token is never written to the workspace
//! state file or to a log, and `Secret` prints as redacted.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Said when the host has no per-user data directory to keep a token in.
const NO_DIRECTORY: &str = "The account cannot be kept: this computer names no per-user data folder, \
and Proofread will not store an access token anywhere else.";

/// The longest access token the host accepts.
const MAX_TOKEN_LEN: usize = 512;

/// The longest provider id that names an account file.
const MAX_PROVIDER_LEN: usize = 64;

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

/// Whether `url` names this computer's own loopback host, the one place a
/// token may travel over `http`.
fn is_loopback(url: &reqwest::Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
}

/// Whether `base` is an `http` address on the loopback host. Such a request
/// stays on this computer and must not be handed to a proxy, which would see
/// the token in the clear.
pub(crate) fn is_loopback_http(base: &str) -> bool {
    reqwest::Url::parse(base.trim()).is_ok_and(|url| url.scheme() == "http" && is_loopback(&url))
}

/// The origin of `base` (`scheme://host[:port]`, the port only when it is not
/// the scheme's default) when a token may be sent there: an `https` address,
/// or an `http` one on the loopback host.
///
/// It is the address [`AccountStore::connect`] binds a token connected for
/// `base` to, and so the one a reviewer is told the token will be sent to.
pub fn token_origin(base: &str) -> Option<String> {
    let url = reqwest::Url::parse(base.trim()).ok()?;
    let secure = match url.scheme() {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let loopback = is_loopback(&url);
    if !(secure || loopback) || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let origin = url.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// Whether `name` is the name of a Windows device, or starts with it and a dot
/// (`con`, `prn`, `aux`, `nul`, `com1`-`com9`, `lpt1`-`lpt9`). Windows opens the
/// device for such a file name whatever its extension (`con.token`), whatever
/// its case.
fn is_windows_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Whether `provider` names its own account file: the name is kept exactly as
/// it is, and only in lowercase, so two ids can never share a file, not even
/// on a file system that ignores case. A Windows device name is no file name.
fn names_a_file(provider: &str) -> bool {
    !is_windows_device_name(provider)
        && provider.len() <= MAX_PROVIDER_LEN
        && provider
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && provider.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_' | '.')
        })
}

/// The accounts the reviewer connected, keyed by provider id and bound to the
/// origin each was connected for.
#[derive(Clone, Debug)]
pub struct AccountStore {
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
    pub fn in_data_home(data_home: Option<&Path>) -> Self {
        Self {
            directory: data_home.map(|home| home.join("accounts")),
        }
    }

    fn file(&self, provider: &str) -> Option<PathBuf> {
        if !names_a_file(provider) {
            return None;
        }
        Some(self.directory.as_ref()?.join(format!("{provider}.token")))
    }

    /// The connected account's token, when there is one and it was connected
    /// for the origin of `base`, and `base` is an address a token may be sent
    /// to.
    pub(crate) fn token(&self, provider: &str, base: &str) -> Option<Secret> {
        let origin = token_origin(base)?;
        let text = fs::read_to_string(self.file(provider)?).ok()?;
        // A file without a recorded origin is one line: it is not sent.
        let (bound, token) = text.trim().split_once('\n')?;
        let token = token.trim();
        (bound.trim() == origin && !token.is_empty() && !token.contains(char::is_whitespace))
            .then(|| Secret::new(token))
    }

    /// Whether an account is connected for `provider` that would be sent to
    /// `base`: one connected for the same origin, which is one a token may be
    /// sent to.
    pub fn is_connected(&self, provider: &str, base: &str) -> bool {
        self.token(provider, base).is_some()
    }

    /// Keeps `token` as the account for `provider`, bound to the origin of
    /// `base`, the API address the provider uses now.
    pub fn connect(&self, provider: &str, base: &str, token: &str) -> Result<(), String> {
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
        let Some(origin) = token_origin(base) else {
            return Err(
                "The account cannot be kept: Proofread sends an access token only to an \
                 https:// address, and this provider's API address is not one."
                    .to_owned(),
            );
        };
        let Some(directory) = &self.directory else {
            return Err(NO_DIRECTORY.to_owned());
        };
        let Some(file) = self.file(provider) else {
            return Err(
                "The account cannot be kept: this provider's id cannot name an account.".to_owned(),
            );
        };
        create_private_dir(directory)
            .and_then(|()| write_private(&file, &format!("{origin}\n{token}\n")))
            .map_err(|error| format!("The account could not be kept: {error}"))
    }

    /// Forgets the account for `provider`, with any copy a write that did not
    /// finish left beside it.
    pub fn forget(&self, provider: &str) -> Result<(), String> {
        let Some(file) = self.file(provider) else {
            return Ok(());
        };
        remove_if_present(&staging(&file))
            .and_then(|()| remove_if_present(&file))
            .map_err(|error| format!("The account could not be removed: {error}"))
    }
}

/// Where a token file is written before it is renamed into place.
fn staging(path: &Path) -> PathBuf {
    path.with_extension("token.new")
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Creates the accounts directory readable only by the current user, and
/// narrows one that already exists.
#[cfg(unix)]
fn create_private_dir(directory: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
}

/// Windows keeps the directory under the per-user `%LOCALAPPDATA%` tree; see
/// [`write_private`].
#[cfg(not(unix))]
fn create_private_dir(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // Written beside the target and renamed into place, so a reader never sees
    // a half-written file. A staging file a crash left behind is removed first,
    // so the one written is always new, and so never wider than 0600.
    let staging = staging(path);
    remove_if_present(&staging)?;
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staging)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&staging, path));
    if written.is_err() {
        let _ = fs::remove_file(&staging);
    }
    written
}

/// Windows (and any other non-Unix target) has no mode bits to narrow. The file
/// is kept under the per-user `%LOCALAPPDATA%` tree, whose default access list
/// admits only that user, the system and administrators, and is written beside
/// the target and renamed into place like the Unix path.
#[cfg(not(unix))]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let staging = staging(path);
    remove_if_present(&staging)?;
    let written = fs::write(&staging, text).and_then(|()| fs::rename(&staging, path));
    if written.is_err() {
        let _ = fs::remove_file(&staging);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://api.github.com";

    fn directory(line: u32) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("proofread-accounts-{}-{line}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory
    }

    #[test]
    fn a_connected_token_is_kept_privately_and_can_be_forgotten() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        assert!(!store.is_connected("github", BASE));

        store.connect("github", BASE, "  ghp_example  ").unwrap();
        assert_eq!(store.token("github", BASE).unwrap().expose(), "ghp_example");
        assert!(
            store.token("other", BASE).is_none(),
            "accounts are per provider"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(store.file("github").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "only the current user may read it");
        }

        store.forget("github").unwrap();
        assert!(!store.is_connected("github", BASE));
        store.forget("github").unwrap();
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_token_that_cannot_be_one_is_refused_before_anything_is_kept() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        assert!(store.connect("github", BASE, "   ").is_err());
        assert!(store.connect("github", BASE, "two words").is_err());
        assert!(!directory.exists(), "a refused token leaves no file behind");
    }

    #[test]
    fn without_a_data_directory_no_token_is_kept_anywhere() {
        let store = AccountStore::in_data_home(None);
        let error = store.connect("github", BASE, "ghp_example").unwrap_err();
        assert!(error.contains("per-user data folder"), "{error}");
        assert!(!store.is_connected("github", BASE));
        assert!(store.forget("github").is_ok());
    }

    #[test]
    fn a_secret_never_prints() {
        let secret = Secret::new("ghp_hidden");
        assert!(!format!("{secret:?}").contains("hidden"));
    }

    #[test]
    fn a_token_is_bound_to_the_origin_it_was_connected_for() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        store
            .connect("github", "https://API.GitHub.com:443/v3/", "ghp_example")
            .unwrap();
        assert_eq!(
            fs::read_to_string(store.file("github").unwrap()).unwrap(),
            "https://api.github.com\nghp_example\n",
            "the origin is recorded beside the token, in its plain form"
        );
        for same in [
            "https://api.github.com",
            "https://api.github.com/",
            "https://api.github.com/api/v3",
        ] {
            assert!(store.is_connected("github", same), "{same}");
        }
        for other in [
            "https://api.attacker.example",
            "https://api.github.com:8443",
            "http://api.github.com",
            "https://github.com",
            "https://user@api.github.com",
            "not an address",
            "",
        ] {
            assert!(store.token("github", other).is_none(), "{other}");
            assert!(!store.is_connected("github", other), "{other}");
        }
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_address_a_token_may_not_be_sent_to_cannot_be_connected() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        for base in [
            "http://api.example.test",
            "http://127.0.0.2:8080",
            "ftp://api.example.test",
            "file:///tmp/api",
            "https://user:password@api.example.test",
            "",
        ] {
            let error = store.connect("github", base, "ghp_example").unwrap_err();
            assert!(error.contains("https://"), "{base}: {error}");
        }
        assert!(
            !directory.exists(),
            "a refused address leaves no file behind"
        );
        for loopback in ["http://127.0.0.1:9", "http://[::1]:9", "http://localhost:9"] {
            store.connect("github", loopback, "ghp_example").unwrap();
            assert!(store.is_connected("github", loopback), "{loopback}");
        }
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_token_kept_before_origins_were_recorded_is_not_sent() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        fs::create_dir_all(directory.join("accounts")).unwrap();
        fs::write(store.file("github").unwrap(), "ghp_example\n").unwrap();
        assert!(store.token("github", BASE).is_none());
        assert!(!store.is_connected("github", BASE));

        store.connect("github", BASE, "ghp_example").unwrap();
        assert!(
            store.is_connected("github", BASE),
            "connecting again binds it"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn an_http_address_off_this_computer_never_reads_a_token() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        fs::create_dir_all(directory.join("accounts")).unwrap();
        // Written by hand: connecting refuses such an address.
        fs::write(
            store.file("github").unwrap(),
            "http://api.example.test\nghp_example\n",
        )
        .unwrap();
        assert!(store.token("github", "http://api.example.test").is_none());
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn ids_that_a_file_name_would_change_have_no_account() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        for id in [
            "git:hub",
            "git@hub",
            "git/hub",
            "../github",
            ".hidden",
            "",
            "GitHub",
            "gitHub",
            "con",
            "CON",
            "nul",
            "prn",
            "aux",
            "com1",
            "com9",
            "lpt1",
            "lpt9",
            "con.x",
            "aux.token",
            "Com1",
        ] {
            assert!(store.connect(id, BASE, "ghp_example").is_err(), "{id}");
            assert!(!store.is_connected(id, BASE), "{id}");
        }
        assert!(!directory.exists(), "nothing was kept for them");
        for id in ["console", "com10", "com0", "lpt", "x.con", "a-nul"] {
            assert!(store.file(id).is_some(), "{id} names its own file");
        }
    }

    #[test]
    fn forgetting_leaves_no_staging_file_and_connecting_clears_one() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        let file = store.file("github").unwrap();
        let staging = staging(&file);

        // A crash between writing and renaming left a staging file behind.
        store.connect("github", BASE, "ghp_example").unwrap();
        fs::write(&staging, "https://api.github.com\nghp_half_written\n").unwrap();
        store.forget("github").unwrap();
        assert!(!file.exists() && !staging.exists());

        // A leftover one, even a wider one, is not reused.
        fs::write(&staging, "left over").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&staging, fs::Permissions::from_mode(0o644)).unwrap();
        }
        store.connect("github", BASE, "ghp_example").unwrap();
        assert!(!staging.exists(), "connecting leaves no staging file");
        assert_eq!(store.token("github", BASE).unwrap().expose(), "ghp_example");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn the_accounts_directory_is_private_to_the_current_user() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        store.connect("github", BASE, "ghp_example").unwrap();
        assert_eq!(mode(&directory.join("accounts")), 0o700, "created private");

        fs::set_permissions(
            directory.join("accounts"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        store.connect("github", BASE, "ghp_example").unwrap();
        assert_eq!(mode(&directory.join("accounts")), 0o700, "narrowed");
        let _ = fs::remove_dir_all(&directory);
    }
}
