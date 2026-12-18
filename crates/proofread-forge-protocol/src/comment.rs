use proofread_review_discussion::{Reaction, ThreadComment};

use crate::fields::{MAX_REACTION_KEY, body_text, flag, identity, optional, short_text};
use crate::value::{Request, Value, as_array, as_object, as_string, echo, field, only};

pub(crate) const COMMENT_SCHEMA: &str = "proofread.forge-comment/1";

pub(crate) const MAX_AUTHOR: usize = 100;
const MAX_TIME: usize = 40;
pub(crate) const MAX_COMMENT_ID: usize = 40;
const MAX_URL: usize = 300;
const MAX_REACTIONS: usize = 50;
const MAX_REACTION_NAMES: usize = 20;
const MAX_COUNT: f64 = 1_000_000.;

/// The fields of a comment in a thread; the last four are left out when there
/// is nothing to say.
pub(crate) const COMMENT_FIELDS: [&str; 9] = [
    "id",
    "author",
    "created_at",
    "body",
    "url",
    "handle",
    "edited",
    "reactions",
    "may_react",
];

pub(crate) fn reactions_from(value: &Value, at: &str) -> Result<Vec<Reaction>, String> {
    let items = as_array(value, at)?;
    if items.len() > MAX_REACTIONS {
        return Err(format!("{at} may name at most {MAX_REACTIONS} reactions"));
    }
    let mut reactions: Vec<Reaction> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("{at} {index}");
        let fields = as_object(item, &at)?;
        only(fields, &["key", "count", "mine", "names"], &at)?;
        let key = identity(field(fields, "key", &at)?, "key", &at, MAX_REACTION_KEY)?;
        if reactions.iter().any(|reaction| reaction.key == key) {
            return Err(format!("{at} repeats `{key}`"));
        }
        let count = match field(fields, "count", &at)? {
            Value::Number(count) if count.fract() == 0. && *count >= 1. && *count <= MAX_COUNT => {
                *count as usize
            }
            _ => return Err(format!("{at} count must be a whole number from 1")),
        };
        let names = match optional(fields, "names") {
            None => Vec::new(),
            Some(names) => as_array(names, &at)?
                .iter()
                .map(|name| crate::fields::one_line(name, "name", &at, MAX_AUTHOR))
                .collect::<Result<Vec<_>, _>>()?,
        };
        if names.len() > MAX_REACTION_NAMES {
            return Err(format!("{at} may carry at most {MAX_REACTION_NAMES} names"));
        }
        let mine = optional(fields, "mine").map_or(Ok(false), |mine| flag(mine, "mine"))?;
        reactions.push(Reaction {
            key,
            count,
            mine,
            names,
        });
    }
    Ok(reactions)
}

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
    let said = |name: &str| optional(fields, name).map_or(Ok(false), |value| flag(value, name));
    let handle = optional(fields, "handle")
        .map(|value| crate::fields::handle(value, at))
        .transpose()?;
    let reactions = optional(fields, "reactions").map_or_else(
        || Ok(Vec::new()),
        |value| reactions_from(value, &format!("{at} reactions")),
    )?;
    Ok(ThreadComment::new(
        short_text(fields, "id", at, MAX_COMMENT_ID)?,
        short_text(fields, "author", at, MAX_AUTHOR)?,
        short_text(fields, "created_at", at, MAX_TIME)?,
        body_text(field(fields, "body", at)?, at)?,
        url,
    )
    .with_handle(handle)
    .with_edited(said("edited")?)
    .with_reactions(reactions, said("may_react")?))
}

pub(crate) fn translate_comment(value: &Value, request: &Request) -> Result<ThreadComment, String> {
    let at = "the created comment";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "comment"], at)?;
    echo(fields, request, at)?;
    let comment = as_object(field(fields, "comment", at)?, "comment")?;
    only(comment, &COMMENT_FIELDS, "comment")?;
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
