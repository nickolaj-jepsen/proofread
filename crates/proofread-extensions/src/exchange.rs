//! Host-managed provider requests.
//!
//! A forge provider cannot reach the network and is never given an account
//! token. When it needs data it answers a review request with a *fetch*: a
//! bounded list of read-only requests by path. The host resolves each path
//! against the provider's API base, attaches the connected account's credential
//! when there is one, performs the requests on a background thread, and calls
//! the provider again with the responses. The provider therefore computes from
//! plain data, and the credential exists only inside this module's
//! [`perform`], on the host's side of the boundary.
//!
//! # Rules the host enforces
//!
//! - Only `GET` is expressible in a fetch. A write (a reply, a submitted
//!   review) is a different contract: a provider *prepares* it, Proofread shows
//!   it to the reviewer, and only the reviewer's confirmation makes the host
//!   send it through [`perform_write`], once.
//! - A path is origin-relative: it starts with a single `/`, has no
//!   authority, backslash, whitespace, control character, fragment or `..`
//!   segment, so a provider cannot steer a request, or the credential, to
//!   another host.
//! - A provider chooses only the `Accept` header, from plain media-type
//!   characters; it cannot set `Authorization` or any other header.
//! - Requests per round, rounds per request, and bytes per response are
//!   bounded, and redirects are followed only a few times (and never carry the
//!   credential to another host).

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use proofread_forge_protocol::Value;

use crate::accounts::Secret;

/// The most requests one fetch may carry.
pub(crate) const MAX_REQUESTS_PER_ROUND: usize = 128;

/// The most fetch rounds one open may take before the host gives up.
pub(crate) const MAX_ROUNDS: u32 = 6;

/// The most bytes of one response the host reads.
pub(crate) const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// The most bytes of text responses handed back to the script in one call.
///
/// The runtime marshals strings under its own allowance, so file content does
/// not cross it at all: a provider refers to a content response by id and the
/// host reads the bytes itself.
pub(crate) const MAX_TEXT_BYTES: usize = 768 * 1024;

const MAX_PATH: usize = 2048;
const MAX_LINK: usize = 2048;
const MAX_ACCEPT: usize = 128;
const MAX_ID: usize = 64;
const WORKERS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(20);

/// How a response body is handed back to the provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BodyUse {
    /// The provider parses the body, so it receives it as text.
    Text,
    /// The body is file content the provider only refers to by id.
    Content,
}

/// One read-only request a provider asked the host to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProviderRequest {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) accept: Option<String>,
    pub(crate) body: BodyUse,
}

/// What came back for one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProviderResponse {
    pub(crate) id: String,
    pub(crate) status: u16,
    /// Whether the host attached an account credential to this request.
    pub(crate) authenticated: bool,
    pub(crate) body_use: BodyUse,
    /// The body, unless it was longer than [`MAX_RESPONSE_BYTES`].
    pub(crate) body: Option<Vec<u8>>,
    /// The `Link` header, which a provider follows to read a list page by page.
    pub(crate) link: Option<String>,
}

/// Why a round of requests produced no responses at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unreachable(pub(crate) String);

/// Reads the requests a provider's fetch answer carries.
pub(crate) fn read_requests(value: &Value) -> Result<Vec<ProviderRequest>, String> {
    let Value::Array(items) = value else {
        return Err("`requests` must be an array".to_owned());
    };
    if items.is_empty() {
        return Err("a fetch must carry at least one request".to_owned());
    }
    if items.len() > MAX_REQUESTS_PER_ROUND {
        return Err(format!(
            "a fetch may carry at most {MAX_REQUESTS_PER_ROUND} requests; got {}",
            items.len()
        ));
    }
    let mut requests: Vec<ProviderRequest> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("request {index}");
        let Value::Object(fields) = item else {
            return Err(format!("{at} must be an object"));
        };
        let mut id = None;
        let mut path = None;
        let mut accept = None;
        let mut body = BodyUse::Text;
        let mut method = "GET".to_owned();
        for (name, value) in fields {
            match (name.as_str(), value) {
                ("id", Value::String(value)) => id = Some(value.clone()),
                ("path", Value::String(value)) => path = Some(value.clone()),
                ("method", Value::String(value)) => method = value.clone(),
                ("accept", Value::String(value)) => accept = Some(value.clone()),
                ("accept", Value::Null) => {}
                ("body", Value::String(value)) => {
                    body = match value.as_str() {
                        "text" => BodyUse::Text,
                        "content" => BodyUse::Content,
                        other => {
                            return Err(format!(
                                "{at} body must be `text` or `content`, got {other:?}"
                            ));
                        }
                    }
                }
                (other, _) => return Err(format!("{at} has an unexpected or malformed `{other}`")),
            }
        }
        if method != "GET" {
            return Err(format!(
                "{at} asks for {method}; the host performs only read-only GET requests"
            ));
        }
        let id = id.ok_or_else(|| format!("{at} is missing `id`"))?;
        if id.is_empty()
            || id.len() > MAX_ID
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':'))
        {
            return Err(format!("{at} id must be at most {MAX_ID} token characters"));
        }
        if requests.iter().any(|request| request.id == id) {
            return Err(format!("{at} reuses the id `{id}`"));
        }
        let path = path.ok_or_else(|| format!("{at} is missing `path`"))?;
        validate_path(&path).map_err(|problem| format!("{at}: {problem}"))?;
        if let Some(accept) = &accept
            && !is_media_type(accept)
        {
            return Err(format!("{at} accept is not a plain media type"));
        }
        requests.push(ProviderRequest {
            id,
            path,
            accept,
            body,
        });
    }
    Ok(requests)
}

/// Whether `accept` is a plain media type a provider may ask for.
pub(crate) fn is_media_type(accept: &str) -> bool {
    !accept.is_empty()
        && accept.len() <= MAX_ACCEPT
        && accept.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '/' | '+' | '.' | ';' | '=' | ',' | '-' | '_' | ' ' | '*'
                )
        })
}

/// Whether `path` stays on the provider's own API origin.
pub(crate) fn validate_path(path: &str) -> Result<(), String> {
    if path.len() > MAX_PATH {
        return Err("the path is too long".to_owned());
    }
    if !path.starts_with('/') || path.starts_with("//") {
        return Err("a path must start with a single `/`".to_owned());
    }
    if path
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '\\' | '#' | '@'))
    {
        return Err("a path may not contain whitespace, `\\`, `#`, `@` or controls".to_owned());
    }
    let route = path.split('?').next().unwrap_or_default();
    if route.split('/').any(|segment| {
        let lowered = segment.to_ascii_lowercase();
        segment == ".."
            || segment == "."
            || lowered == "%2e%2e"
            || lowered == "%2e"
            || lowered.contains("%2f")
    }) {
        return Err("a path may not contain `.`/`..` segments or encoded slashes".to_owned());
    }
    Ok(())
}

/// Performs one round of requests against `base`, attaching `token` to each.
///
/// This runs on a background thread. The one place the credential becomes a
/// header is here; the response carries only whether it was attached.
pub(crate) fn perform(
    base: &str,
    token: Option<&Secret>,
    requests: &[ProviderRequest],
) -> Result<Vec<ProviderResponse>, Unreachable> {
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(3))
        .user_agent("Proofread")
        .build()
        .map_err(|_| Unreachable("the network client could not start".to_owned()))?;
    let base = base.trim_end_matches('/');

    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Result<ProviderResponse, Unreachable>>>> =
        requests.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(requests.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(request) = requests.get(index) else {
                        return;
                    };
                    let outcome = one(&client, base, token, request);
                    *slots[index].lock().unwrap() = Some(outcome);
                }
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap()
                .unwrap_or_else(|| Err(Unreachable("a request was not performed".to_owned())))
        })
        .collect()
}

fn one(
    client: &reqwest::blocking::Client,
    base: &str,
    token: Option<&Secret>,
    request: &ProviderRequest,
) -> Result<ProviderResponse, Unreachable> {
    use std::io::Read as _;

    let mut builder = client.get(format!("{base}{}", request.path));
    if let Some(accept) = &request.accept {
        builder = builder.header(reqwest::header::ACCEPT, accept.as_str());
    }
    if let Some(token) = token {
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| Unreachable("the connected token cannot be sent".to_owned()))?;
        value.set_sensitive(true);
        builder = builder.header(reqwest::header::AUTHORIZATION, value);
    }
    let response = builder.send().map_err(describe)?;
    let status = response.status().as_u16();
    let link = response
        .headers()
        .get(reqwest::header::LINK)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= MAX_LINK)
        .map(str::to_owned);
    let mut body = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| Unreachable("the response was interrupted".to_owned()))?;
    let body = (body.len() <= MAX_RESPONSE_BYTES).then_some(body);
    Ok(ProviderResponse {
        id: request.id.clone(),
        status,
        authenticated: token.is_some(),
        body_use: request.body,
        body,
        link,
    })
}

/// One write a provider prepared and the reviewer confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WriteRequest {
    /// An origin-relative path, resolved against the provider's API base.
    pub(crate) path: String,
    /// The JSON text of the body, exactly as the reviewer was shown it.
    pub(crate) body: String,
    pub(crate) accept: Option<String>,
}

/// What the forge answered to a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WriteResponse {
    pub(crate) status: u16,
    pub(crate) body: Option<Vec<u8>>,
}

/// Why a write ended without any answer. The forge may or may not have acted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NoAnswer(pub(crate) String);

/// Sends one write with `token`, once.
///
/// There are no retries and no redirects: a redirected `POST` could be turned
/// into a different request, and a retry could post twice. This runs on a
/// background thread and is the one place a credential is attached to a write.
pub(crate) fn perform_write(
    base: &str,
    token: Option<&Secret>,
    request: &WriteRequest,
) -> Result<WriteResponse, NoAnswer> {
    use std::io::Read as _;

    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Proofread")
        .build()
        .map_err(|_| NoAnswer("the network client could not start".to_owned()))?;
    let url = format!("{}{}", base.trim_end_matches('/'), request.path);
    let mut builder = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(request.body.clone());
    if let Some(accept) = &request.accept {
        builder = builder.header(reqwest::header::ACCEPT, accept.as_str());
    }
    if let Some(token) = token {
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                .map_err(|_| NoAnswer("the connected token cannot be sent".to_owned()))?;
        value.set_sensitive(true);
        builder = builder.header(reqwest::header::AUTHORIZATION, value);
    }
    let response = builder
        .send()
        .map_err(|error| NoAnswer(describe(error).0))?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    let read = response
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut body);
    // The status line arrived, so the forge did answer; a body cut short is
    // still an answer, only one the provider cannot read.
    let body = (read.is_ok() && body.len() <= MAX_RESPONSE_BYTES).then_some(body);
    Ok(WriteResponse { status, body })
}

fn describe(error: reqwest::Error) -> Unreachable {
    let reason = if error.is_timeout() {
        "the request timed out"
    } else if error.is_connect() {
        "the connection was refused or could not be made"
    } else {
        "the request could not be completed"
    };
    Unreachable(reason.to_owned())
}

/// [`read_requests`] of the runtime's `value`, converted as the host converts
/// a provider's answer.
#[cfg(test)]
fn parse_requests(value: &ComponentDataValue) -> Result<Vec<ProviderRequest>, String> {
    read_requests(&crate::forge::plain(value)?)
}

#[cfg(test)]
use gpui_shell::ComponentDataValue;

#[cfg(test)]
mod tests {
    use super::*;

    fn object(fields: Vec<(&str, ComponentDataValue)>) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn one_request(path: &str) -> ComponentDataValue {
        ComponentDataValue::Array(vec![object(vec![
            ("id", string("a")),
            ("path", string(path)),
        ])])
    }

    #[test]
    fn a_provider_path_cannot_leave_its_api_origin() {
        for good in [
            "/repos/octo/proofread/pulls/12",
            "/repos/o/r/contents/src/lib.rs?ref=abc123",
        ] {
            assert!(parse_requests(&one_request(good)).is_ok(), "{good}");
        }
        for bad in [
            "https://evil.example/x",
            "//evil.example/x",
            "repos/no-slash",
            "/repos/../admin",
            "/a/%2e%2e/b",
            "/a b",
            "/a\\b",
            "/a#frag",
            "/user@evil.example",
            "/a%2Fb",
        ] {
            assert!(parse_requests(&one_request(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_reads_are_expressible_and_requests_are_bounded() {
        let write = ComponentDataValue::Array(vec![object(vec![
            ("id", string("a")),
            ("path", string("/x")),
            ("method", string("POST")),
        ])]);
        assert!(parse_requests(&write).unwrap_err().contains("GET"));

        let header = ComponentDataValue::Array(vec![object(vec![
            ("id", string("a")),
            ("path", string("/x")),
            ("authorization", string("Bearer stolen")),
        ])]);
        assert!(
            parse_requests(&header).is_err(),
            "a provider cannot name any header but accept"
        );

        let too_many = ComponentDataValue::Array(
            (0..=MAX_REQUESTS_PER_ROUND)
                .map(|index| {
                    object(vec![
                        ("id", string(&format!("r{index}"))),
                        ("path", string("/x")),
                    ])
                })
                .collect(),
        );
        assert!(parse_requests(&too_many).is_err());
        assert!(parse_requests(&ComponentDataValue::Array(vec![])).is_err());
    }
}
