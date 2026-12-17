use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const NO_DIRECTORY: &str = "The account cannot be kept: this computer names no per-user data folder, \
and Proofread will not store an access token anywhere else.";

const MAX_TOKEN_LEN: usize = 512;

const MAX_PROVIDER_LEN: usize = 64;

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

pub(crate) fn is_loopback_http(base: &str) -> bool {
    reqwest::Url::parse(base.trim()).is_ok_and(|url| url.scheme() == "http" && is_loopback(&url))
}

/// The origin of `base` (`scheme://host[:port]`, the port only when it is not
/// the scheme's default) when a token may be sent there: an `https` address,
/// or an `http` one on the loopback host.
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

/// Windows opens the device for such a file name whatever its extension
/// (`con.token`), whatever its case.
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
/// on a file system that ignores case.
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

#[derive(Clone, Debug)]
pub struct AccountStore {
    directory: Option<PathBuf>,
}

impl AccountStore {
    #[cfg(test)]
    pub(crate) fn at(data_home: &Path) -> Self {
        Self::in_data_home(Some(data_home))
    }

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

    pub(crate) fn token(&self, provider: &str, base: &str) -> Option<Secret> {
        let origin = token_origin(base)?;
        let text = fs::read_to_string(self.file(provider)?).ok()?;
        // A file without a recorded origin is one line: it is not sent.
        let (bound, token) = text.trim().split_once('\n')?;
        let token = token.trim();
        (bound.trim() == origin && !token.is_empty() && !token.contains(char::is_whitespace))
            .then(|| Secret::new(token))
    }

    pub fn is_connected(&self, provider: &str, base: &str) -> bool {
        self.token(provider, base).is_some()
    }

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

    pub fn forget(&self, provider: &str) -> Result<(), String> {
        let Some(file) = self.file(provider) else {
            return Ok(());
        };
        remove_if_present(&staging(&file))
            .and_then(|()| remove_if_present(&file))
            .map_err(|error| format!("The account could not be removed: {error}"))
    }
}

fn staging(path: &Path) -> PathBuf {
    path.with_extension("token.new")
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(unix)]
fn create_private_dir(directory: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn create_private_dir(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // A staging file a crash left behind is removed first,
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
/// admits only that user, the system and administrators.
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

        store.connect("github", BASE, "ghp_example").unwrap();
        fs::write(&staging, "https://api.github.com\nghp_half_written\n").unwrap();
        store.forget("github").unwrap();
        assert!(!file.exists() && !staging.exists());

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
