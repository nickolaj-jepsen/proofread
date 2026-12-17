use proofread_review_discussion::ThreadComment;

use crate::fields::{body_text, optional, short_text};
use crate::value::{Request, Value, as_object, as_string, echo, field, only};

pub(crate) const COMMENT_SCHEMA: &str = "proofread.forge-comment/1";

pub(crate) const MAX_AUTHOR: usize = 100;
const MAX_TIME: usize = 40;
pub(crate) const MAX_COMMENT_ID: usize = 40;
const MAX_URL: usize = 300;

pub(crate) fn comment_from(fields: &[(String, Value)], at: &str) -> Result<ThreadComment, String> {
    let url = match optional(fields, "url") {
        None => None,
        Some(value) => {
            let url = as_string(value, &format!("{at} url"))?;
            if url.chars().count() > MAX_URL
                || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err(format!("{at} url must be a plain address"));
            }
            Some(url.to_owned())
        }
    };
    Ok(ThreadComment::new(
        short_text(fields, "id", at, MAX_COMMENT_ID)?,
        short_text(fields, "author", at, MAX_AUTHOR)?,
        short_text(fields, "created_at", at, MAX_TIME)?,
        body_text(field(fields, "body", at)?, at)?,
        url,
    ))
}

pub(crate) fn translate_comment(value: &Value, request: &Request) -> Result<ThreadComment, String> {
    let at = "the created comment";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "comment"], at)?;
    echo(fields, request, at)?;
    let comment = as_object(field(fields, "comment", at)?, "comment")?;
    only(
        comment,
        &["id", "author", "created_at", "body", "url"],
        "comment",
    )?;
    comment_from(comment, "comment")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Operation;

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

    fn request() -> Request<'static> {
        Request {
            generation: 7,
            provider: "github",
            operation: Operation::Other,
        }
    }

    fn answer(generation: f64, provider: &str) -> Value {
        object(vec![
            ("schema", string(COMMENT_SCHEMA)),
            ("request", Value::Number(generation)),
            ("provider", string(provider)),
            (
                "comment",
                object(vec![
                    ("id", string("2002")),
                    ("author", string("grace")),
                    ("created_at", string("2026-01-02T03:04:05Z")),
                    ("body", string("Thanks!")),
                ]),
            ),
        ])
    }

    #[test]
    fn a_created_comment_for_another_generation_or_provider_is_refused() {
        let comment = translate_comment(&answer(7., "github"), &request()).expect("valid");
        assert_eq!((comment.id(), comment.body()), ("2002", "Thanks!"));
        let error = translate_comment(&answer(6., "github"), &request()).expect_err("refused");
        assert!(error.contains("generation 7 is current"), "{error}");
        let error = translate_comment(&answer(7., "gitlab"), &request()).expect_err("refused");
        assert!(error.contains("another provider"), "{error}");
    }
}
