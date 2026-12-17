//! Signing in on the forge's own page: the OAuth 2.0 device authorization
//! grant (RFC 8628), as GitHub and others offer it to an application that has
//! no browser of its own.
//!
//! The host asks the forge for a code ([`request_code`]), shows the reviewer
//! the short user code and the page to enter it on, and asks again every few
//! seconds whether it was approved ([`poll`]). The approved token is kept in
//! the [`AccountStore`] here, bound to the origin of the provider's API address
//! like a pasted one, and is never returned: no caller of this module, the
//! window and the plugin included, holds it. The device code that stands for
//! the sign-in while it waits is a [`Secret`] too.
//!
//! Nothing here is GitHub's by name. The addresses, the application's public
//! client id and the scope are what a provider declared; no client secret is
//! sent, because a desktop application cannot keep one.

use std::fmt;
use std::time::Duration;

use crate::accounts::{AccountStore, Secret, token_origin};
use crate::exchange::client_for;

/// The longest endpoint or page address accepted.
const MAX_ADDRESS: usize = 300;
/// The longest client id accepted.
const MAX_CLIENT: usize = 100;
/// The longest scope accepted.
const MAX_SCOPE: usize = 200;
/// The longest user code shown to the reviewer.
const MAX_USER_CODE: usize = 32;
/// The longest device code kept while waiting.
const MAX_DEVICE_CODE: usize = 512;
/// The most bytes of an answer read: these answers are a few short fields.
const MAX_ANSWER: u64 = 16 * 1024;
/// The wait between two polls when the forge names none (RFC 8628, 3.2).
const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);
/// How much longer to wait after the forge said `slow_down` without naming a
/// new interval (RFC 8628, 3.5).
const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);
/// The longest wait between two polls.
const MAX_INTERVAL: Duration = Duration::from_secs(60);
/// How long a code lasts when the forge says nothing.
const DEFAULT_LIFETIME: Duration = Duration::from_secs(15 * 60);
/// The longest the host waits for an approval, whatever the forge says.
const MAX_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// The grant type of a device-code token request.
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Where and as which application a provider's reviewers sign in.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceEndpoints {
    /// The device authorization endpoint, where a code is asked for.
    code: String,
    /// The token endpoint, where the approval is asked about.
    token: String,
    client: String,
    scope: String,
}

impl fmt::Debug for DeviceEndpoints {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceEndpoints")
            .field("code", &self.code)
            .field("token", &self.token)
            .field("client", &self.client)
            .field("scope", &self.scope)
            .finish()
    }
}

/// Whether `address` is one the host may post a sign-in to: `https`, or `http`
/// on this computer's loopback host, with no user name, password, query or
/// fragment.
fn is_endpoint(address: &str) -> bool {
    address.len() <= MAX_ADDRESS
        && !address.contains(char::is_whitespace)
        && token_origin(address).is_some()
        && reqwest::Url::parse(address)
            .is_ok_and(|url| url.query().is_none() && url.fragment().is_none())
}

impl DeviceEndpoints {
    /// Checks what a provider declared: two endpoint addresses, its
    /// application's public client id and the scope it asks for.
    pub fn new(code: &str, token: &str, client: &str, scope: &str) -> Result<Self, String> {
        if !is_endpoint(code) || !is_endpoint(token) {
            return Err(format!(
                "a sign-in's `code` and `token` must be https:// addresses of at most \
                 {MAX_ADDRESS} characters with no query"
            ));
        }
        if client.is_empty()
            || client.len() > MAX_CLIENT
            || !client
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            return Err(format!(
                "a sign-in's `client` must be 1 to {MAX_CLIENT} letters, digits, `-`, `_` or `.`"
            ));
        }
        if scope.len() > MAX_SCOPE || !scope.chars().all(|ch| ch.is_ascii_graphic() || ch == ' ') {
            return Err(format!(
                "a sign-in's `scope` must be at most {MAX_SCOPE} printable characters"
            ));
        }
        Ok(Self {
            code: code.to_owned(),
            token: token.to_owned(),
            client: client.to_owned(),
            scope: scope.to_owned(),
        })
    }

    /// The same sign-in at another origin: each endpoint keeps its path and
    /// takes the scheme, host and port of `origin`. A host decision, for a
    /// self-hosted instance or a test server, as the API address override is.
    pub fn at_origin(&self, origin: &str) -> Result<Self, String> {
        let origin = reqwest::Url::parse(origin.trim())
            .map_err(|_| "the sign-in address is not an address".to_owned())?;
        let moved = |address: &str| -> Result<String, String> {
            let mut url = reqwest::Url::parse(address)
                .map_err(|_| "the sign-in address is not an address".to_owned())?;
            url.set_scheme(origin.scheme())
                .and_then(|()| url.set_host(origin.host_str()).map_err(|_| ()))
                .and_then(|()| url.set_port(origin.port()))
                .map_err(|()| "the sign-in address cannot take that origin".to_owned())?;
            Ok(url.to_string())
        };
        Self::new(
            &moved(&self.code)?,
            &moved(&self.token)?,
            &self.client,
            &self.scope,
        )
    }
}

/// A sign-in the forge started and the reviewer has yet to approve.
pub struct Pending {
    device_code: Secret,
    user_code: String,
    page: String,
    interval: Duration,
    lifetime: Duration,
}

impl fmt::Debug for Pending {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pending")
            .field("device_code", &self.device_code)
            .field("user_code", &self.user_code)
            .field("page", &self.page)
            .field("interval", &self.interval)
            .field("lifetime", &self.lifetime)
            .finish()
    }
}

impl Pending {
    /// The short code the reviewer types on the forge's page.
    pub fn user_code(&self) -> &str {
        &self.user_code
    }

    /// The forge's page the code is entered on.
    pub fn page(&self) -> &str {
        &self.page
    }

    /// How long to wait before the first poll.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// How long the code lasts.
    pub fn lifetime(&self) -> Duration {
        self.lifetime
    }
}

/// What one poll found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    /// Not approved yet, or the forge could not be reached this time: ask
    /// again after the same interval.
    Waiting,
    /// The forge asked to be polled less often: ask again after this interval.
    SlowDown(Duration),
    /// Approved: the account is kept.
    Connected,
    /// The sign-in ended without an account, in words for the reviewer.
    Failed(String),
}

/// A field of an answer as a string, when it is one.
fn text<'a>(answer: &'a serde_json::Value, field: &str) -> Option<&'a str> {
    answer.get(field).and_then(serde_json::Value::as_str)
}

/// A field of an answer as a number of seconds, when it is one.
fn seconds(answer: &serde_json::Value, field: &str) -> Option<Duration> {
    answer
        .get(field)
        .and_then(serde_json::Value::as_u64)
        .map(Duration::from_secs)
}

/// The error code of an answer, when it names one in plain characters. It is
/// the forge's text, so only a short code is ever repeated to the reviewer.
fn error_code(answer: &serde_json::Value) -> Option<&str> {
    text(answer, "error").filter(|code| {
        !code.is_empty()
            && code.len() <= 64
            && code
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
    })
}

/// Posts `form` to `address` and reads the JSON it answers, whatever the
/// status: GitHub answers a refusal with `200`, the standard with `400`.
fn post(address: &str, form: &[(&str, &str)]) -> Result<serde_json::Value, String> {
    use std::io::Read as _;

    let client = client_for(address)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "the network client could not start".to_owned())?;
    let response = client
        .post(address)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(form)
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                "the request timed out".to_owned()
            } else {
                "the forge could not be reached".to_owned()
            }
        })?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    response
        .take(MAX_ANSWER + 1)
        .read_to_end(&mut body)
        .map_err(|_| "the answer was interrupted".to_owned())?;
    if body.len() as u64 > MAX_ANSWER {
        return Err(format!("the forge's answer was too long (HTTP {status})"));
    }
    serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .filter(serde_json::Value::is_object)
        .ok_or_else(|| format!("the forge's answer could not be read (HTTP {status})"))
}

/// Says why the forge refused to start a sign-in or to finish one, for the
/// error codes RFC 6749 and RFC 8628 name and the ones GitHub adds.
fn refusal(code: Option<&str>) -> String {
    match code {
        Some("device_flow_disabled") => {
            "Signing in this way is turned off for Proofread's app on the forge. Paste an access \
             token instead."
                .to_owned()
        }
        Some("incorrect_client_credentials" | "invalid_client" | "unauthorized_client") => {
            "The forge does not know Proofread's app. Paste an access token instead.".to_owned()
        }
        Some("expired_token") => {
            "The code expired before it was approved. Start the sign-in again.".to_owned()
        }
        Some("access_denied") => "The sign-in was cancelled on the forge's page.".to_owned(),
        Some(code) => format!("The forge refused the sign-in ({code})."),
        None => "The forge refused the sign-in.".to_owned(),
    }
}

/// Asks the forge for a code the reviewer can approve. This runs on a
/// background thread.
pub fn request_code(endpoints: &DeviceEndpoints) -> Result<Pending, String> {
    let mut form = vec![("client_id", endpoints.client.as_str())];
    if !endpoints.scope.is_empty() {
        form.push(("scope", endpoints.scope.as_str()));
    }
    let answer = post(&endpoints.code, &form)
        .map_err(|problem| format!("The sign-in could not start: {problem}."))?;
    if answer.get("error").is_some() {
        return Err(refusal(error_code(&answer)));
    }
    let device_code = text(&answer, "device_code")
        .filter(|code| {
            !code.is_empty()
                && code.len() <= MAX_DEVICE_CODE
                && code.chars().all(|ch| ch.is_ascii_graphic())
        })
        .ok_or_else(|| "The forge's answer named no usable code.".to_owned())?;
    let user_code = text(&answer, "user_code")
        .filter(|code| {
            !code.is_empty()
                && code.len() <= MAX_USER_CODE
                && code.chars().all(|ch| ch.is_ascii_graphic())
        })
        .ok_or_else(|| "The forge's answer named no code to enter.".to_owned())?;
    // RFC 8628 names it `verification_uri`; some forges said `verification_url`.
    let page = text(&answer, "verification_uri")
        .or_else(|| text(&answer, "verification_url"))
        .filter(|page| {
            page.len() <= MAX_ADDRESS
                && !page.contains(char::is_whitespace)
                && token_origin(page).is_some()
        })
        .ok_or_else(|| "The forge's answer named no https:// page to sign in on.".to_owned())?;
    let interval = seconds(&answer, "interval")
        .unwrap_or(DEFAULT_INTERVAL)
        .clamp(Duration::from_secs(1), MAX_INTERVAL);
    let lifetime = seconds(&answer, "expires_in")
        .unwrap_or(DEFAULT_LIFETIME)
        .clamp(Duration::from_secs(1), MAX_LIFETIME);
    Ok(Pending {
        device_code: Secret::new(device_code),
        user_code: user_code.to_owned(),
        page: page.to_owned(),
        interval,
        lifetime,
    })
}

/// Asks the forge whether `pending` was approved, and when it was, keeps the
/// token as `provider`'s account bound to the origin of `base`, the API address
/// the provider uses now. This runs on a background thread.
pub fn poll(
    endpoints: &DeviceEndpoints,
    pending: &Pending,
    accounts: &AccountStore,
    provider: &str,
    base: &str,
) -> Poll {
    let form = [
        ("client_id", endpoints.client.as_str()),
        ("device_code", pending.device_code.expose()),
        ("grant_type", GRANT_TYPE),
    ];
    // A network failure is not the end: RFC 8628 asks the client to keep
    // polling until the code expires.
    let Ok(answer) = post(&endpoints.token, &form) else {
        return Poll::Waiting;
    };
    if let Some(token) = text(&answer, "access_token") {
        return match accounts.connect(provider, base, token) {
            Ok(()) => Poll::Connected,
            Err(problem) => Poll::Failed(problem),
        };
    }
    match error_code(&answer) {
        Some("authorization_pending") => Poll::Waiting,
        Some("slow_down") => Poll::SlowDown(
            seconds(&answer, "interval")
                .unwrap_or(pending.interval + SLOW_DOWN_STEP)
                .clamp(pending.interval, MAX_INTERVAL),
        ),
        code => Poll::Failed(refusal(code)),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread::JoinHandle;

    use super::*;

    const PROVIDER: &str = "fake";
    const BASE: &str = "https://api.example.com";

    /// A server on the loopback host that answers each connection with the next
    /// scripted JSON body and returns the request lines and bodies it received.
    fn fake(answers: Vec<&'static str>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut received = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let read = stream.read(&mut chunk).unwrap();
                    received.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&received).to_string();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|value| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if body.len() >= length {
                            let first = head.lines().next().unwrap_or_default();
                            requests.push(format!("{first}\n{body}"));
                            break;
                        }
                    }
                    if read == 0 {
                        break;
                    }
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (origin, seen)
    }

    fn endpoints(origin: &str) -> DeviceEndpoints {
        DeviceEndpoints::new(
            &format!("{origin}/login/device/code"),
            &format!("{origin}/login/oauth/access_token"),
            "Ov23liPublicClient",
            "repo",
        )
        .unwrap()
    }

    struct Store {
        accounts: AccountStore,
        directory: PathBuf,
    }

    impl Store {
        fn new(line: u32) -> Self {
            let directory = std::env::temp_dir()
                .join(format!("proofread-device-{}-{line}", std::process::id()));
            let _ = std::fs::remove_dir_all(&directory);
            Self {
                accounts: AccountStore::at(&directory),
                directory,
            }
        }
    }

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    const CODE: &str = r#"{"device_code":"dev-123","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#;

    #[test]
    fn a_code_is_asked_for_with_the_client_and_scope_and_no_secret() {
        let (origin, seen) = fake(vec![CODE]);
        let pending = request_code(&endpoints(&origin)).unwrap();
        assert_eq!(pending.user_code(), "WDJB-MJHT");
        assert_eq!(pending.page(), "https://github.com/login/device");
        assert_eq!(pending.interval(), Duration::from_secs(5));
        assert_eq!(pending.lifetime(), Duration::from_secs(900));
        assert!(!format!("{pending:?}").contains("dev-123"), "{pending:?}");
        let seen = seen.join().unwrap();
        assert_eq!(
            seen,
            ["POST /login/device/code HTTP/1.1\nclient_id=Ov23liPublicClient&scope=repo"]
        );
    }

    #[test]
    fn a_refused_start_says_why() {
        let (origin, _seen) = fake(vec![r#"{"error":"device_flow_disabled"}"#]);
        let problem = request_code(&endpoints(&origin)).unwrap_err();
        assert!(problem.contains("turned off"), "{problem}");
    }

    #[test]
    fn a_page_that_is_not_https_is_not_shown() {
        let (origin, _seen) = fake(vec![
            r#"{"device_code":"d","user_code":"U","verification_uri":"http://phish.example/device"}"#,
        ]);
        let problem = request_code(&endpoints(&origin)).unwrap_err();
        assert!(problem.contains("https://"), "{problem}");
    }

    #[test]
    fn polling_waits_slows_down_then_keeps_the_approved_token_for_the_api_origin() {
        let store = Store::new(line!());
        let (origin, seen) = fake(vec![
            CODE,
            r#"{"error":"authorization_pending"}"#,
            r#"{"error":"slow_down","interval":10}"#,
            r#"{"access_token":"gho_approved","token_type":"bearer","scope":"repo"}"#,
        ]);
        let endpoints = endpoints(&origin);
        let pending = request_code(&endpoints).unwrap();
        let poll = |pending: &Pending| poll(&endpoints, pending, &store.accounts, PROVIDER, BASE);
        assert_eq!(poll(&pending), Poll::Waiting);
        assert_eq!(poll(&pending), Poll::SlowDown(Duration::from_secs(10)));
        assert!(!store.accounts.is_connected(PROVIDER, BASE));
        assert_eq!(poll(&pending), Poll::Connected);
        assert!(store.accounts.is_connected(PROVIDER, BASE));
        assert_eq!(
            store.accounts.token(PROVIDER, BASE).unwrap().expose(),
            "gho_approved"
        );
        let seen = seen.join().unwrap();
        assert_eq!(
            seen[1],
            "POST /login/oauth/access_token HTTP/1.1\nclient_id=Ov23liPublicClient&device_code=dev-123&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"
        );
    }

    #[test]
    fn a_slow_down_without_an_interval_waits_five_seconds_longer() {
        let store = Store::new(line!());
        let (origin, _seen) = fake(vec![CODE, r#"{"error":"slow_down"}"#]);
        let endpoints = endpoints(&origin);
        let pending = request_code(&endpoints).unwrap();
        assert_eq!(
            poll(&endpoints, &pending, &store.accounts, PROVIDER, BASE),
            Poll::SlowDown(Duration::from_secs(10))
        );
    }

    #[test]
    fn an_expired_or_denied_sign_in_ends_without_an_account() {
        let store = Store::new(line!());
        let (origin, _seen) = fake(vec![
            CODE,
            r#"{"error":"expired_token"}"#,
            r#"{"error":"access_denied"}"#,
        ]);
        let endpoints = endpoints(&origin);
        let pending = request_code(&endpoints).unwrap();
        let Poll::Failed(expired) = poll(&endpoints, &pending, &store.accounts, PROVIDER, BASE)
        else {
            panic!("an expired code is the end");
        };
        assert!(expired.contains("expired"), "{expired}");
        let Poll::Failed(denied) = poll(&endpoints, &pending, &store.accounts, PROVIDER, BASE)
        else {
            panic!("a denied sign-in is the end");
        };
        assert!(denied.contains("cancelled"), "{denied}");
        assert!(!store.accounts.is_connected(PROVIDER, BASE));
    }

    #[test]
    fn an_unreachable_forge_is_polled_again() {
        let store = Store::new(line!());
        let (origin, _seen) = fake(vec![CODE]);
        let endpoints = endpoints(&origin);
        let pending = request_code(&endpoints).unwrap();
        // The server answered once and is gone.
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            poll(&endpoints, &pending, &store.accounts, PROVIDER, BASE),
            Poll::Waiting
        );
    }

    #[test]
    fn only_secure_endpoints_and_plain_client_ids_are_accepted() {
        let ok = "https://github.com/login/device/code";
        let token = "https://github.com/login/oauth/access_token";
        assert!(DeviceEndpoints::new(ok, token, "Ov23li", "repo").is_ok());
        assert!(DeviceEndpoints::new("http://github.com/code", token, "Ov23li", "repo").is_err());
        assert!(DeviceEndpoints::new(ok, "https://u:p@github.com/t", "Ov23li", "repo").is_err());
        assert!(DeviceEndpoints::new(ok, &format!("{token}?x=1"), "Ov23li", "repo").is_err());
        assert!(DeviceEndpoints::new(ok, token, "", "repo").is_err());
        assert!(DeviceEndpoints::new(ok, token, "a&b", "repo").is_err());
        assert!(DeviceEndpoints::new(ok, token, "Ov23li", "repo\nx").is_err());
    }

    #[test]
    fn another_origin_keeps_the_paths() {
        let moved = DeviceEndpoints::new(
            "https://github.com/login/device/code",
            "https://github.com/login/oauth/access_token",
            "Ov23li",
            "repo",
        )
        .unwrap()
        .at_origin("http://127.0.0.1:4567")
        .unwrap();
        assert_eq!(moved.code, "http://127.0.0.1:4567/login/device/code");
        assert_eq!(
            moved.token,
            "http://127.0.0.1:4567/login/oauth/access_token"
        );
    }
}
