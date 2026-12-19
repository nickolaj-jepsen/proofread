use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const NO_DIRECTORY: &str = "The account cannot be kept: this computer names no per-user data folder, \
and Proofread will not store an access token anywhere else.";

const MAX_TOKEN_LEN: usize = 512;

const MAX_PROVIDER_LEN: usize = 64;

/// An access token in memory. Only this crate can read it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// What was typed or given as an access token, when it can be one.
    pub fn access_token(typed: &str) -> Result<Self, String> {
        let token = typed.trim();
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
        Ok(Self::new(token))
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

/// What the forge last said about a kept token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Accepted,
    /// The forge does not know the token (HTTP 401).
    Refused,
    Limited(Limit),
}

/// What the forge does not let a token do that it does know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limit {
    pub why: String,
    /// The request that met it, and `None` for the question whose token it is.
    /// Only the same request can show that the limit is gone.
    pub met: Option<LimitedRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitedRequest {
    /// The web address of the pull request or repository.
    pub address: String,
    pub operation: String,
}

/// Which token file something was learned of. Another token is another file,
/// and nothing here is derived from what the file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenFile {
    modified: u64,
    inode: u64,
}

impl TokenFile {
    fn at(path: &Path) -> Option<Self> {
        let data = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
        let modified = data.modified().ok()?;
        let modified = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&data);
        #[cfg(not(unix))]
        let inode = 0;
        Some(Self {
            modified: u64::try_from(modified.as_nanos()).ok()?,
            inode,
        })
    }

    fn from_json(value: &serde_json::Value) -> Option<Self> {
        Some(Self {
            modified: value["modified"].as_u64()?,
            inode: value["inode"].as_u64()?,
        })
    }
}

/// What is known of a kept token. It never holds the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRecord {
    pub login: Option<String>,
    pub standing: Standing,
    /// Seconds since the Unix epoch.
    pub checked_at: u64,
}

impl AccountRecord {
    fn to_json(&self, of: TokenFile) -> String {
        let (standing, limit) = match &self.standing {
            Standing::Accepted => ("accepted", None),
            Standing::Refused => ("refused", None),
            Standing::Limited(limit) => ("limited", Some(limit)),
        };
        let limit = limit.map(|limit| {
            serde_json::json!({
                "why": limit.why,
                "met": limit.met.as_ref().map(|met| {
                    serde_json::json!({"address": met.address, "operation": met.operation})
                }),
            })
        });
        serde_json::json!({
            "version": 1,
            "token_file": {"modified": of.modified, "inode": of.inode},
            "login": self.login,
            "standing": standing,
            "limit": limit,
            "checked_at": self.checked_at,
        })
        .to_string()
    }

    fn from_json(text: &str, of: TokenFile) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        if value["version"] != 1 || TokenFile::from_json(&value["token_file"]) != Some(of) {
            return None;
        }
        let limit = || {
            let (limit, text) = (&value["limit"], |value: &serde_json::Value| {
                value.as_str().map(str::to_owned)
            });
            let met = match &limit["met"] {
                serde_json::Value::Null => None,
                met => Some(LimitedRequest {
                    address: text(&met["address"])?,
                    operation: text(&met["operation"])?,
                }),
            };
            Some(Limit {
                why: text(&limit["why"])?,
                met,
            })
        };
        Some(Self {
            login: value["login"].as_str().map(str::to_owned),
            standing: match value["standing"].as_str()? {
                "accepted" => Standing::Accepted,
                "refused" => Standing::Refused,
                "limited" => Standing::Limited(limit()?),
                _ => return None,
            },
            checked_at: value["checked_at"].as_u64()?,
        })
    }
}

/// A token file, whoever it was kept for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptAccount {
    pub provider: String,
    /// The origin the token is for. A file that names none is never sent.
    pub origin: Option<String>,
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
        self.keep(provider, base, &Secret::access_token(token)?)
    }

    /// Replaces the provider's token. What was known of the old one goes first,
    /// so it is never read as being about the new one.
    pub fn keep(&self, provider: &str, base: &str, token: &Secret) -> Result<(), String> {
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
            .and_then(|()| remove_if_present(&record_of(&file)))
            .and_then(|()| write_private(&file, &format!("{origin}\n{}\n", token.expose())))
            .map_err(|error| format!("The account could not be kept: {error}"))
    }

    pub fn forget(&self, provider: &str) -> Result<(), String> {
        let Some(file) = self.file(provider) else {
            return Ok(());
        };
        remove_if_present(&staging(&file))
            .and_then(|()| remove_if_present(&file))
            .and_then(|()| remove_if_present(&record_of(&file)))
            .map_err(|error| format!("The account could not be removed: {error}"))
    }

    /// The file of the kept token, to say later what was learned of which.
    pub fn token_file(&self, provider: &str) -> Option<TokenFile> {
        TokenFile::at(&self.file(provider)?)
    }

    /// What is known of the kept token, and nothing when it was learned of
    /// another file: the token was then replaced from outside.
    pub fn record(&self, provider: &str) -> Option<AccountRecord> {
        let file = self.file(provider)?;
        let of = TokenFile::at(&file)?;
        AccountRecord::from_json(&fs::read_to_string(record_of(&file)).ok()?, of)
    }

    /// Does nothing when `of` is not the kept token's file any more.
    pub fn set_record(
        &self,
        provider: &str,
        of: TokenFile,
        record: &AccountRecord,
    ) -> Result<(), String> {
        let Some(file) = self
            .file(provider)
            .filter(|file| TokenFile::at(file) == Some(of))
        else {
            return Ok(());
        };
        write_private(&record_of(&file), &record.to_json(of))
            .map_err(|error| format!("What is known of the account could not be kept: {error}"))
    }

    /// Every token file, by provider.
    pub fn kept(&self) -> Vec<KeptAccount> {
        let Some(directory) = &self.directory else {
            return Vec::new();
        };
        let mut kept: Vec<KeptAccount> = fs::read_dir(directory)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let name = entry.ok()?.file_name();
                let provider = name.to_str()?.strip_suffix(".token")?;
                let text = fs::read_to_string(self.file(provider)?).ok()?;
                // A file of one line may be a bare token: its text is shown to no one.
                let origin = text
                    .trim()
                    .split_once('\n')
                    .map(|(bound, _)| bound.trim())
                    .filter(|bound| token_origin(bound).as_deref() == Some(*bound))
                    .map(str::to_owned);
                Some(KeptAccount {
                    provider: provider.to_owned(),
                    origin,
                })
            })
            .collect();
        kept.sort_by(|one, other| one.provider.cmp(&other.provider));
        kept
    }
}

fn record_of(token_file: &Path) -> PathBuf {
    token_file.with_extension("json")
}

fn staging(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    path.with_file_name(name)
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

    fn limited() -> AccountRecord {
        AccountRecord {
            login: Some("ada".to_owned()),
            standing: Standing::Limited(Limit {
                why: "It lacks a permission.".to_owned(),
                met: Some(LimitedRequest {
                    address: "https://github.com/octo/proofread/pull/12".to_owned(),
                    operation: "open".to_owned(),
                }),
            }),
            checked_at: 1_700_000_000,
        }
    }

    #[test]
    fn what_is_known_of_a_token_goes_with_it_and_never_holds_it() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        let record = limited();
        assert_eq!(store.token_file("github"), None);

        store.connect("github", BASE, "ghp_first").unwrap();
        let first = store.token_file("github").expect("a token is kept");
        assert_eq!(store.record("github"), None, "a new token is not checked");
        store.set_record("github", first, &record).unwrap();
        assert_eq!(store.record("github"), Some(record.clone()));
        let text = fs::read_to_string(directory.join("accounts/github.json")).unwrap();
        assert!(!text.contains("ghp_first"), "{text}");

        store.connect("github", BASE, "ghp_second").unwrap();
        assert_eq!(store.record("github"), None, "it was about the old token");
        let second = store.token_file("github").expect("a token is kept");
        let itself = AccountRecord {
            standing: Standing::Limited(Limit {
                why: "Not approved.".to_owned(),
                met: None,
            }),
            ..record
        };
        store.set_record("github", second, &itself).unwrap();
        assert_eq!(store.record("github"), Some(itself));
        store.forget("github").unwrap();
        assert_eq!(
            fs::read_dir(directory.join("accounts")).unwrap().count(),
            0,
            "nothing is left of a forgotten account"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn what_was_learned_of_one_token_file_is_never_said_of_another() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        let token = directory.join("accounts/github.token");
        store.connect("github", BASE, "ghp_first").unwrap();
        let first = store.token_file("github").expect("a token is kept");
        let aside = directory.join("first");
        fs::copy(&token, &aside).unwrap();
        let modified = fs::metadata(&token).unwrap().modified().unwrap();

        // Another window replaces it while an answer about the first is on its way.
        AccountStore::at(&directory)
            .connect("github", BASE, "ghp_second")
            .unwrap();
        store.set_record("github", first, &limited()).unwrap();
        assert_eq!(store.record("github"), None);
        assert!(!directory.join("accounts/github.json").exists());

        let second = store.token_file("github").expect("a token is kept");
        store.set_record("github", second, &limited()).unwrap();
        // An older file put in its place keeps its own time.
        let put_back = fs::File::options().write(true).open(&aside).unwrap();
        put_back.set_modified(modified).unwrap();
        fs::rename(&aside, &token).unwrap();
        assert_eq!(store.record("github"), None, "that was of the second");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_token_file_changed_from_outside_is_not_described_by_the_old_record() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        store.connect("github", BASE, "ghp_first").unwrap();
        let record = AccountRecord {
            login: None,
            standing: Standing::Refused,
            checked_at: 1,
        };
        let first = store.token_file("github").expect("a token is kept");
        store.set_record("github", first, &record).unwrap();
        assert_eq!(store.record("github"), Some(record));
        let file = fs::File::options()
            .write(true)
            .open(directory.join("accounts/github.token"))
            .unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(store.record("github"), None);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn every_token_file_is_listed_with_its_origin_and_never_its_token() {
        let directory = directory(line!());
        let store = AccountStore::at(&directory);
        assert!(store.kept().is_empty());
        store
            .connect("gitlab", "https://gitlab.com", "glpat_one")
            .unwrap();
        store.connect("github", BASE, "ghp_two").unwrap();
        let accounts = directory.join("accounts");
        fs::write(accounts.join("bare.token"), "ghp_bare\n").unwrap();
        fs::write(accounts.join("odd.token"), "ghp_odd\nghp_more\n").unwrap();
        fs::write(accounts.join("notes.txt"), "not an account").unwrap();
        let kept = store.kept();
        let listed: Vec<_> = kept
            .iter()
            .map(|kept| (kept.provider.as_str(), kept.origin.as_deref()))
            .collect();
        assert_eq!(
            listed,
            [
                ("bare", None),
                ("github", Some(BASE)),
                ("gitlab", Some("https://gitlab.com")),
                ("odd", None),
            ]
        );
        assert!(!format!("{kept:?}").contains("ghp_"), "{kept:?}");
        let _ = fs::remove_dir_all(&directory);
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
