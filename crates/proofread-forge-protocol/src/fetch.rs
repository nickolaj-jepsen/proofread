use crate::fields::{is_media_type, validate_path};
use crate::graphql;
use crate::value::{Request, Value, as_object, echo, field, only, to_json};

pub(crate) const FETCH_SCHEMA: &str = "proofread.forge-fetch/1";

pub(crate) const MAX_REQUESTS_PER_ROUND: usize = 128;

const MAX_ID: usize = 64;

const MAX_QUERY: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyUse {
    Text,
    Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRequest {
    id: String,
    path: String,
    accept: Option<String>,
    body: BodyUse,
    query: Option<String>,
}

impl ProviderRequest {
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
            query: None,
        })
    }

    /// The body of a GraphQL read, which is sent as a `POST` and changes
    /// nothing. `None` for every other read.
    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn accept(&self) -> Option<&str> {
        self.accept.as_deref()
    }

    pub fn body(&self) -> BodyUse {
        self.body
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderResponse {
    pub id: String,
    pub status: u16,
    pub authenticated: bool,
    pub body_use: BodyUse,
    /// The body, unless it was longer than the host reads of one response.
    pub body: Option<Vec<u8>>,
    pub link: Option<String>,
}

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
        let mut document = None;
        let mut variables = None;
        for (name, value) in fields {
            match (name.as_str(), value) {
                ("id", Value::String(value)) => id = Some(value.clone()),
                ("path", Value::String(value)) => path = Some(value.clone()),
                ("method", Value::String(value)) => method = value.clone(),
                ("accept", Value::String(value)) => accept = Some(value.clone()),
                ("accept", Value::Null) => {}
                ("query", Value::String(value)) => document = Some(value.clone()),
                ("variables", Value::Object(_)) => variables = Some(to_json(value)),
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
        let query = match (document, variables) {
            (None, None) => None,
            (None, Some(_)) => return Err(format!("{at} has `variables` and no `query`")),
            (Some(document), variables) => {
                graphql::check_path(&path)
                    .and_then(|()| graphql::check_read(&document))
                    .map_err(|problem| format!("{at}: {problem}"))?;
                let body = serde_json::json!({
                    "query": document,
                    "variables": variables.unwrap_or_else(|| serde_json::json!({})),
                })
                .to_string();
                if body.len() > MAX_QUERY {
                    return Err(format!("{at} query is larger than {MAX_QUERY} bytes"));
                }
                Some(body)
            }
        };
        requests.push(ProviderRequest {
            id,
            path,
            accept,
            body,
            query,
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
    fn a_graphql_request_is_a_read_at_a_graphql_address() {
        let ask = |path: &str, query: &str| {
            read_requests(&Value::Array(vec![object(vec![
                ("id", string("a")),
                ("path", string(path)),
                ("query", string(query)),
                ("variables", object(vec![("n", Value::Number(12.))])),
            ])]))
        };
        let read = ask("/graphql", "query($n: Int!) { a(b: $n) { c } }").expect("a read");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(read[0].query().unwrap()).unwrap(),
            serde_json::json!({
                "query": "query($n: Int!) { a(b: $n) { c } }",
                "variables": {"n": 12},
            })
        );
        assert!(ask("/graphql", "mutation { a { b } }").is_err());
        assert!(
            ask("/repos/octo/proofread/issues", "query { a }").is_err(),
            "a POST there could write"
        );
        assert_eq!(read_requests(&one_request("/x")).unwrap()[0].query(), None);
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
