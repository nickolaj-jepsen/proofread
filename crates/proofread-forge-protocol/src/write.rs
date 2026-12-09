//! A write a provider prepared: the one request the host sends only once the
//! reviewer confirmed it.
//!
//! A provider can never cause a send by itself. For `reply` (and `submit`) it
//! *prepares* the write: it answers with `proofread.forge-write/1`, a
//! description of exactly one request. What is read here refuses what the host
//! will not send; the host then shows the reviewer where it goes and what it
//! says, and only the reviewer's confirmation makes it send, once.
//!
//! # Wire shape
//!
//! `proofread.forge-write/1`:
//! `{schema, request, provider, write: {method: "POST", path, body, accept?,
//! destination, account?}}`. `path` is origin-relative to the provider's own API
//! address and has no query; `body` is a JSON object. When the operation
//! carried text the reviewer wrote, that text must appear unchanged as a string
//! in `body`, so a provider cannot show one thing and send another. A
//! submission's `body` is the review request, read back against what the
//! reviewer selected (the host's `submission` module documents that reading).

use crate::comment::MAX_AUTHOR;
use crate::fields::{is_media_type, optional, short_text, validate_path};
use crate::value::{Operation, Request, Value, as_object, as_string, describe, echo, field, only};

/// The schema of a provider's answer that prepares one write.
pub const WRITE_SCHEMA: &str = "proofread.forge-write/1";

/// The most bytes the JSON body of a prepared review may have.
pub const MAX_SUBMISSION_WRITE_BYTES: usize = 512 * 1024;

const MAX_WRITE_BODY: usize = 20_000;
const MAX_DESTINATION: usize = 300;

/// A write the provider described, validated: the one request the host may
/// send once the reviewer confirms it.
///
/// `R` is what a submission's body was read back as (see [`translate_write`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedWrite<R> {
    review: Option<R>,
    path: String,
    body: serde_json::Value,
    accept: Option<String>,
    destination: String,
    account: Option<String>,
}

impl<R> PreparedWrite<R> {
    /// The review request it carries, read back from the request itself, when
    /// the operation was a submission.
    pub fn review(&self) -> Option<&R> {
        self.review.as_ref()
    }

    /// The origin-relative path the request goes to.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The JSON body of the request, exactly as it will be sent.
    pub fn body(&self) -> &serde_json::Value {
        &self.body
    }

    /// The media type the request asks for, when the provider named one.
    pub fn accept(&self) -> Option<&str> {
        self.accept.as_deref()
    }

    /// Where the provider says it goes, in its own words.
    pub fn destination(&self) -> &str {
        &self.destination
    }

    /// The account the forge says the write will be made as.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }
}

/// The answer's body as the JSON that is sent and checked: what is validated
/// is what goes out (a field a provider names twice is the one that is sent).
fn to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Null => serde_json::Value::Null,
        Value::Boolean(flag) => (*flag).into(),
        Value::Number(number) => {
            if number.fract() == 0. && number.abs() < 9e15 {
                (*number as i64).into()
            } else {
                serde_json::Number::from_f64(*number).map_or(serde_json::Value::Null, Into::into)
            }
        }
        Value::String(text) => text.clone().into(),
        Value::Array(items) => items.iter().map(to_json).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| (name.clone(), to_json(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
    }
}

/// Whether `text` appears unchanged as a string anywhere in `value`.
fn carries(value: &serde_json::Value, text: &str) -> bool {
    match value {
        serde_json::Value::String(found) => found == text,
        serde_json::Value::Array(items) => items.iter().any(|item| carries(item, text)),
        serde_json::Value::Object(fields) => fields.values().any(|item| carries(item, text)),
        _ => false,
    }
}

/// Reads a provider's description of one write and refuses what the host will
/// not send: another method, a path that leaves the provider's API, a body that
/// is not an object, or one that does not carry the reviewer's own text.
///
/// The answer must echo `request`'s generation and provider. When the request
/// is a submission, `read_review` reads the body back against what the
/// reviewer selected, and a body it refuses is refused; it is not asked
/// otherwise.
pub fn translate_write<R>(
    value: &Value,
    request: &Request,
    read_review: impl FnOnce(&serde_json::Value) -> Result<R, String>,
) -> Result<PreparedWrite<R>, String> {
    let at = "the prepared request";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "write"], at)?;
    echo(fields, request, at)?;
    let write = as_object(field(fields, "write", at)?, "write")?;
    only(
        write,
        &["method", "path", "body", "accept", "destination", "account"],
        "write",
    )?;
    let method = as_string(field(write, "method", "write")?, "method")?;
    if method != "POST" {
        return Err(format!(
            "the host sends only the POST of a reply; the provider asked for {method}"
        ));
    }
    let path = as_string(field(write, "path", "write")?, "path")?.to_owned();
    validate_path(&path).map_err(|problem| format!("write path: {problem}"))?;
    if path.contains('?') {
        return Err("write path: a write has no query".to_owned());
    }
    let body = match field(write, "body", "write")? {
        Value::Object(_) => to_json(field(write, "body", "write")?),
        other => {
            return Err(format!(
                "write body must be an object, got {}",
                describe(other)
            ));
        }
    };
    let encoded = serde_json::to_string(&body).map_err(|error| error.to_string())?;
    let bound = match request.operation {
        Operation::Submit => MAX_SUBMISSION_WRITE_BYTES,
        _ => MAX_WRITE_BODY,
    };
    if encoded.len() > bound {
        return Err(format!("write body is larger than {bound} bytes"));
    }
    if let Operation::Reply { text } = request.operation
        && !carries(&body, text)
    {
        return Err("the prepared request does not carry the reviewer's text unchanged".to_owned());
    }
    // A submission is read back from the request itself: the host knows what the
    // reviewer selected, and refuses a request that carries more, less or
    // something changed.
    let review = match request.operation {
        Operation::Submit => Some(
            read_review(&body)
                .map_err(|problem| format!("the prepared review was refused: {problem}"))?,
        ),
        _ => None,
    };
    let accept = match optional(write, "accept") {
        None => None,
        Some(value) => {
            let accept = as_string(value, "write accept")?;
            // The same plain media-type rule a fetch applies.
            if !is_media_type(accept) {
                return Err("write accept is not a plain media type".to_owned());
            }
            Some(accept.to_owned())
        }
    };
    let destination = short_text(write, "destination", "write", MAX_DESTINATION)?;
    let account = match optional(write, "account") {
        None => None,
        Some(_) => Some(short_text(write, "account", "write", MAX_AUTHOR)?),
    };
    Ok(PreparedWrite {
        review,
        path,
        body,
        accept,
        destination,
        account,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn reply_request(text: &str) -> Request<'_> {
        Request {
            generation: 7,
            provider: "github",
            operation: Operation::Reply { text },
        }
    }

    fn prepared(method: &str, path: &str, body: Value) -> Value {
        object(vec![
            ("schema", string(WRITE_SCHEMA)),
            ("request", Value::Number(7.)),
            ("provider", string("github")),
            (
                "write",
                object(vec![
                    ("method", string(method)),
                    ("path", string(path)),
                    ("body", body),
                    ("destination", string("Reply in thread 1001")),
                ]),
            ),
        ])
    }

    /// Reads a reply's write; a reply carries no review to read back.
    fn translate_prepared(value: &Value, request: &Request) -> Result<PreparedWrite<()>, String> {
        translate_write(value, request, |_| -> Result<(), String> {
            panic!("only a submission's body is read back")
        })
    }

    const REPLY_PATH: &str = "/repos/octo/proofread/pulls/12/comments/1001/replies";

    #[test]
    fn a_prepared_reply_is_only_the_one_post_carrying_the_reviewers_text() {
        let request = reply_request("Thanks!");
        let body = || object(vec![("body", string("Thanks!"))]);
        match translate_prepared(&prepared("POST", REPLY_PATH, body()), &request) {
            Ok(write) => {
                assert_eq!(write.path(), REPLY_PATH);
                assert_eq!(write.body(), &serde_json::json!({"body": "Thanks!"}));
            }
            other => panic!("{other:?}"),
        }
        for (method, path, why) in [
            ("DELETE", REPLY_PATH, "another method"),
            ("PUT", REPLY_PATH, "another method"),
            ("GET", REPLY_PATH, "a read is not a write"),
            ("POST", "https://evil.example/x", "another host"),
            ("POST", "//evil.example/x", "another host"),
            ("POST", "/repos/../admin", "outside the API"),
            (
                "POST",
                "/repos/o/r/pulls/1/comments/1/replies?x=1",
                "a query",
            ),
            ("POST", "repos/no-slash", "not origin-relative"),
        ] {
            assert!(
                translate_prepared(&prepared(method, path, body()), &request).is_err(),
                "{why}: {method} {path}"
            );
        }
        // A provider cannot show one text and send another.
        let other = object(vec![("body", string("Something else"))]);
        assert!(
            translate_prepared(&prepared("POST", REPLY_PATH, other), &request)
                .unwrap_err()
                .contains("reviewer's text")
        );
        assert!(
            translate_prepared(&prepared("POST", REPLY_PATH, string("Thanks!")), &request).is_err(),
            "a body is an object"
        );
    }

    #[test]
    fn a_prepared_write_for_another_generation_or_provider_is_refused() {
        let body = || object(vec![("body", string("Thanks!"))]);
        let stale = Request {
            generation: 6,
            ..reply_request("Thanks!")
        };
        let error =
            translate_prepared(&prepared("POST", REPLY_PATH, body()), &stale).expect_err("refused");
        assert!(error.contains("generation 6 is current"), "{error}");
        let other = Request {
            provider: "gitlab",
            ..reply_request("Thanks!")
        };
        let error =
            translate_prepared(&prepared("POST", REPLY_PATH, body()), &other).expect_err("refused");
        assert!(error.contains("another provider"), "{error}");
    }
}
