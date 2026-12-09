//! Where an opened review is now.
//!
//! **`revisions`** asks only where the review is now: the provider answers
//! with fetches (a single GET of the review itself) and then with
//! `proofread.forge-revisions/1`: `{schema, request, provider, base: {name,
//! id}, head: {name, id}}`. It touches nothing on screen.

use crate::fields::{MAX_REVISION_ID, MAX_REVISION_NAME, identity, text};
use crate::value::{Request, Value, as_object, echo, field, only};

/// The schema of a provider's answer with where a review is now.
pub const REVISIONS_SCHEMA: &str = "proofread.forge-revisions/1";

/// Where a review's base and head are now, by the names and ids the provider
/// gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeRevisions {
    base: (String, String),
    head: (String, String),
}

impl ForgeRevisions {
    /// The base's name and full id.
    pub fn base(&self) -> (&str, &str) {
        (&self.base.0, &self.base.1)
    }

    /// The head's name and full id.
    pub fn head(&self) -> (&str, &str) {
        (&self.head.0, &self.head.1)
    }
}

/// Reads a provider's answer with where the review is now.
///
/// The answer must echo `request`'s generation and provider.
pub fn translate_revisions(value: &Value, request: &Request) -> Result<ForgeRevisions, String> {
    let at = "the revisions";
    let fields = as_object(value, at)?;
    only(
        fields,
        &["schema", "request", "provider", "base", "head"],
        at,
    )?;
    echo(fields, request, at)?;
    let side = |name: &str| -> Result<(String, String), String> {
        let at = format!("the revisions' {name}");
        let fields = as_object(field(fields, name, &at)?, &at)?;
        only(fields, &["name", "id"], &at)?;
        let name_text = text(field(fields, "name", &at)?, "name", &at, MAX_REVISION_NAME)?;
        let id = identity(field(fields, "id", &at)?, "id", &at, MAX_REVISION_ID)?;
        Ok((name_text, id))
    };
    Ok(ForgeRevisions {
        base: side("base")?,
        head: side("head")?,
    })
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

    fn side(name: &str, id: &str) -> Value {
        object(vec![("name", string(name)), ("id", string(id))])
    }

    fn request() -> Request<'static> {
        Request {
            generation: 5,
            provider: "github",
            operation: Operation::Other,
        }
    }

    fn answer(generation: f64, provider: &str) -> Value {
        object(vec![
            ("schema", string(REVISIONS_SCHEMA)),
            ("request", Value::Number(generation)),
            ("provider", string(provider)),
            ("base", side("main", "aaaa")),
            ("head", side("topic", "bbbb")),
        ])
    }

    #[test]
    fn the_revisions_name_where_the_base_and_head_are() {
        let revisions = translate_revisions(&answer(5., "github"), &request()).expect("valid");
        assert_eq!(revisions.base(), ("main", "aaaa"));
        assert_eq!(revisions.head(), ("topic", "bbbb"));
    }

    #[test]
    fn an_answer_to_another_generation_or_provider_is_refused() {
        let error = translate_revisions(&answer(4., "github"), &request()).expect_err("refused");
        assert!(error.contains("generation 5 is current"), "{error}");
        let error = translate_revisions(&answer(5., "gitlab"), &request()).expect_err("refused");
        assert!(error.contains("another provider"), "{error}");
    }
}
