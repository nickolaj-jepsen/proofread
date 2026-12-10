//! A provider's request for the host to read on its behalf, and what the host
//! read.
//!
//! `proofread.forge-fetch/1`: `{schema, request, provider, requests}`, with
//! `requests` 1 to [`MAX_REQUESTS_PER_ROUND`] objects `{id, path, method?,
//! accept?, body?}`. Only `GET` is expressible; `path` is origin-relative (see
//! [`validate_path`]); a provider chooses only the `Accept` header, from plain
//! media-type characters, and cannot name any other header; `body` is `text`
//! (the default) or `content`.
//!
//! What is read here is only the provider's request. The host resolves each
//! path against the provider's API address, attaches the account's credential
//! and performs the reads; none of that is reachable from here.

use crate::fields::{is_media_type, validate_path};
use crate::value::{Request, Value, as_object, echo, field, only};

/// The schema of an answer that asks the host to make requests first.
pub(crate) const FETCH_SCHEMA: &str = "proofread.forge-fetch/1";

/// The most requests one fetch may carry.
pub(crate) const MAX_REQUESTS_PER_ROUND: usize = 128;

const MAX_ID: usize = 64;

/// How a response body is handed back to the provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyUse {
    /// The provider parses the body, so it receives it as text.
    Text,
    /// The body is file content the provider only refers to by id.
    Content,
}

/// One read-only request the host makes on a provider's behalf: an
/// origin-relative path, an optional plain media type to accept, and how the
/// body is handed back.
///
/// Every request is checked as a fetch checks it, whether a provider asked for
/// it or the host made it from a path a provider named, so the host's
/// transport only ever sends a checked path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRequest {
    id: String,
    path: String,
    accept: Option<String>,
    body: BodyUse,
}

impl ProviderRequest {
    /// A request the host makes itself, checked as a fetch's request is; `at`
    /// names it in a refusal.
    pub fn new(
        id: &str,
        path: &str,
        accept: Option<&str>,
        body: BodyUse,
        at: &str,
    ) -> Result<Self, String> {
        check_id(id, at)?;
        validate_path(path).map_err(|problem| format!("{at}: {problem}"))?;
        check_accept(accept, at)?;
        Ok(Self {
            id: id.to_owned(),
            path: path.to_owned(),
            accept: accept.map(str::to_owned),
            body,
        })
    }

    /// The name the provider refers to the response by.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The origin-relative path to read.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The media type to accept, when one was asked for.
    pub fn accept(&self) -> Option<&str> {
        self.accept.as_deref()
    }

    /// How the body is handed back.
    pub fn body(&self) -> BodyUse {
        self.body
    }
}

/// What came back for one request: the host's own record of what it read,
/// which a review set's sides may then refer to by id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderResponse {
    pub id: String,
    pub status: u16,
    /// Whether the host attached an account credential to this request.
    pub authenticated: bool,
    pub body_use: BodyUse,
    /// The body, unless it was longer than the host reads of one response.
    pub body: Option<Vec<u8>>,
    /// The `Link` header, which a provider follows to read a list page by page.
    pub link: Option<String>,
}

/// Reads the requests a provider's fetch answer carries; the answer must echo
/// `request`'s generation and provider.
pub fn translate_fetch(value: &Value, request: &Request) -> Result<Vec<ProviderRequest>, String> {
    let fields = as_object(value, "the fetch")?;
    only(
        fields,
        &["schema", "request", "provider", "requests"],
        "the fetch",
    )?;
    echo(fields, request, "the fetch")?;
    read_requests(field(fields, "requests", "the fetch")?)
}

/// Reads the requests of a fetch's `requests`.
fn read_requests(value: &Value) -> Result<Vec<ProviderRequest>, String> {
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
        check_id(&id, &at)?;
        if requests.iter().any(|request| request.id == id) {
            return Err(format!("{at} reuses the id `{id}`"));
        }
        let path = path.ok_or_else(|| format!("{at} is missing `path`"))?;
        validate_path(&path).map_err(|problem| format!("{at}: {problem}"))?;
        check_accept(accept.as_deref(), &at)?;
        requests.push(ProviderRequest {
            id,
            path,
            accept,
            body,
        });
    }
    Ok(requests)
}

fn check_id(id: &str, at: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > MAX_ID
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':'))
    {
        return Err(format!("{at} id must be at most {MAX_ID} token characters"));
    }
    Ok(())
}

fn check_accept(accept: Option<&str>, at: &str) -> Result<(), String> {
    if let Some(accept) = accept
        && !is_media_type(accept)
    {
        return Err(format!("{at} accept is not a plain media type"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn string(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn one_request(path: &str) -> Value {
        Value::Array(vec![object(vec![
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
            assert!(read_requests(&one_request(good)).is_ok(), "{good}");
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
            assert!(read_requests(&one_request(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_reads_are_expressible_and_requests_are_bounded() {
        let write = Value::Array(vec![object(vec![
            ("id", string("a")),
            ("path", string("/x")),
            ("method", string("POST")),
        ])]);
        assert!(read_requests(&write).unwrap_err().contains("GET"));

        let header = Value::Array(vec![object(vec![
            ("id", string("a")),
            ("path", string("/x")),
            ("authorization", string("Bearer stolen")),
        ])]);
        assert!(
            read_requests(&header).is_err(),
            "a provider cannot name any header but accept"
        );

        let too_many = Value::Array(
            (0..=MAX_REQUESTS_PER_ROUND)
                .map(|index| {
                    object(vec![
                        ("id", string(&format!("r{index}"))),
                        ("path", string("/x")),
                    ])
                })
                .collect(),
        );
        assert!(read_requests(&too_many).is_err());
        assert!(read_requests(&Value::Array(vec![])).is_err());
    }

    #[test]
    fn a_request_the_host_makes_is_checked_as_a_fetch_is() {
        let made = ProviderRequest::new(
            "original",
            "/repos/o/r/contents/a.rs?ref=aaa",
            Some("application/vnd.github.raw+json"),
            BodyUse::Content,
            "the original side",
        )
        .expect("a path of the provider's own API");
        assert_eq!(made.path(), "/repos/o/r/contents/a.rs?ref=aaa");
        for (id, path, accept) in [
            ("original", "//evil.example/x", None),
            ("original", "/a/../b", None),
            ("has space", "/x", None),
            ("original", "/x", Some("text/plain\r\nAuthorization: x")),
        ] {
            let refused = ProviderRequest::new(id, path, accept, BodyUse::Content, "the side")
                .expect_err("refused");
            assert!(refused.starts_with("the side"), "{refused}");
        }
    }
}
