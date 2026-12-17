use crate::fields::{optional, text};
use crate::value::{Request, Value, as_object, as_string, echo, field, only};

pub const SUBMITTED_SCHEMA: &str = "proofread.forge-submitted/1";

const MAX_REVIEW_ID: usize = 40;
const MAX_REVIEW_URL: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedReview {
    id: String,
    url: Option<String>,
}

impl CreatedReview {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

pub(crate) fn translate_submitted(
    value: &Value,
    request: &Request,
) -> Result<CreatedReview, String> {
    let at = "the created review";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "submitted"], at)?;
    echo(fields, request, at)?;
    let review = as_object(field(fields, "submitted", at)?, "submitted")?;
    only(review, &["id", "url"], "submitted")?;
    let id = text(
        field(review, "id", "submitted")?,
        "id",
        "submitted",
        MAX_REVIEW_ID,
    )?;
    let url = match optional(review, "url") {
        None => None,
        Some(value) => {
            let url = as_string(value, "submitted url")?;
            if url.chars().count() > MAX_REVIEW_URL
                || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err("submitted url must be a plain address".to_owned());
            }
            Some(url.to_owned())
        }
    };
    Ok(CreatedReview { id, url })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Operation;

    const REQUEST: Request = Request {
        generation: 9,
        provider: "github",
        operation: Operation::Other,
    };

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

    fn answer(generation: f64, provider: &str, submitted: Value) -> Value {
        object(vec![
            ("schema", string(SUBMITTED_SCHEMA)),
            ("request", Value::Number(generation)),
            ("provider", string(provider)),
            ("submitted", submitted),
        ])
    }

    #[test]
    fn the_created_review_is_read_from_the_providers_description() {
        let created = answer(
            9.,
            "github",
            object(vec![
                ("id", string("7001")),
                (
                    "url",
                    string("https://github.com/octo/proofread/pull/12#pullrequestreview-7001"),
                ),
            ]),
        );
        let created = translate_submitted(&created, &REQUEST).expect("read");
        assert_eq!(created.id(), "7001");
        assert!(created.url().unwrap().ends_with("pullrequestreview-7001"));
        let stray = answer(
            9.,
            "github",
            object(vec![("id", string("7001")), ("token", string("x"))]),
        );
        assert!(translate_submitted(&stray, &REQUEST).is_err());
    }

    #[test]
    fn an_answer_for_another_generation_or_provider_is_refused() {
        let submitted = || object(vec![("id", string("7001"))]);
        let error =
            translate_submitted(&answer(8., "github", submitted()), &REQUEST).expect_err("stale");
        assert!(error.contains("generation 9 is current"), "{error}");
        let error = translate_submitted(&answer(9., "gitlab", submitted()), &REQUEST)
            .expect_err("another provider");
        assert!(error.contains("another provider"), "{error}");
    }
}
