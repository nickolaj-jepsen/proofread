//! The discussion of an opened review.
//!
//! **`threads`** is a read-only provider operation: the provider cannot reach
//! the network and never sees an account token. It answers with fetches (the
//! host makes them, with the account when there is one) and finally with a
//! `proofread.forge-threads/1` discussion: threads at their locations, and the
//! conversation around them.
//!
//! # Wire shape
//!
//! A comment is `{id, author, created_at, body, url?}`: text exactly as
//! written, never interpreted.
//!
//! `proofread.forge-threads/1`:
//! `{schema, request, provider, threads: [{root, location, comments}],
//! conversation: [{kind, state?, id, author, created_at, body, url?}],
//! truncated: {threads, conversation, summaries}}` where `location` is
//! `{kind: "file", path}` or `{kind: "line", path, current, original}`; a line
//! anchor is `{side: "original" | "modified", line, revision}` and `current` is
//! `null` when the forge no longer places the thread on a line. `kind` of a
//! conversation item is `comment` or `summary` (with its `state`).

use proofread_comparison::Side;
use proofread_review_discussion::{
    ConversationItem, ConversationKind, LineAnchor, MAX_CONVERSATION, MAX_THREAD_COMMENTS,
    MAX_THREADS, SharedThread, ThreadId, ThreadLocation, ThreadSet, Truncation,
};

use crate::comment::{MAX_COMMENT_ID, comment_from};
use crate::fields::{MAX_PATH, MAX_REVISION_ID, flag, identity, optional, short_text};
use crate::value::{
    Operation, Request, Value, as_array, as_object, as_string, describe, echo, field, only,
};

/// The schema of a provider's answer with the discussion of a review.
pub(crate) const THREADS_SCHEMA: &str = "proofread.forge-threads/1";

const MAX_LINE: f64 = 10_000_000.;

fn anchor(value: &Value, at: &str) -> Result<LineAnchor, String> {
    let fields = as_object(value, at)?;
    only(fields, &["side", "line", "revision"], at)?;
    let side = match as_string(field(fields, "side", at)?, "side")? {
        "original" => Side::Original,
        "modified" => Side::Modified,
        other => {
            return Err(format!(
                "{at} side must be `original` or `modified`, got {other:?}"
            ));
        }
    };
    let line = match field(fields, "line", at)? {
        Value::Number(line)
            if line.is_finite() && line.fract() == 0. && *line >= 1. && *line <= MAX_LINE =>
        {
            *line as usize
        }
        other => {
            return Err(format!(
                "{at} line must be a whole line number from 1, got {}",
                describe(other)
            ));
        }
    };
    let revision = identity(
        field(fields, "revision", at)?,
        "revision",
        at,
        MAX_REVISION_ID,
    )?;
    Ok(LineAnchor::new(side, line, revision))
}

fn location(value: &Value, at: &str) -> Result<ThreadLocation, String> {
    let fields = as_object(value, at)?;
    let path = |fields: &[(String, Value)]| short_text(fields, "path", at, MAX_PATH);
    match as_string(field(fields, "kind", at)?, "kind")? {
        "file" => {
            only(fields, &["kind", "path"], at)?;
            Ok(ThreadLocation::File {
                path: path(fields)?,
            })
        }
        "line" => {
            only(fields, &["kind", "path", "current", "original"], at)?;
            let current = match optional(fields, "current") {
                None => None,
                Some(value) => Some(anchor(value, &format!("{at} current"))?),
            };
            Ok(ThreadLocation::Line {
                path: path(fields)?,
                current,
                original: anchor(field(fields, "original", at)?, &format!("{at} original"))?,
            })
        }
        other => Err(format!("{at} kind must be `line` or `file`, got {other:?}")),
    }
}

/// Reads a provider's discussion answer.
///
/// The answer must echo `request`'s generation and provider and answer a
/// request for the discussion of a review, which it then belongs to.
pub(crate) fn translate_threads(value: &Value, request: &Request) -> Result<ThreadSet, String> {
    let at = "the discussion";
    let fields = as_object(value, at)?;
    only(
        fields,
        &[
            "schema",
            "request",
            "provider",
            "threads",
            "conversation",
            "truncated",
        ],
        at,
    )?;
    echo(fields, request, at)?;
    let Operation::Threads { review } = request.operation else {
        return Err("a discussion answers only a request for one".to_owned());
    };
    let items = as_array(field(fields, "threads", at)?, "threads")?;
    if items.len() > MAX_THREADS {
        return Err(format!(
            "the discussion carries {} threads; at most {MAX_THREADS} are accepted",
            items.len()
        ));
    }
    let mut threads: Vec<SharedThread> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("thread {index}");
        let fields = as_object(item, &at)?;
        only(fields, &["root", "location", "comments"], &at)?;
        let root = short_text(fields, "root", &at, MAX_COMMENT_ID)?;
        let id = ThreadId::new(request.provider, &root);
        if threads.iter().any(|thread| thread.id() == &id) {
            return Err(format!("{at} repeats the thread `{root}`"));
        }
        let location = location(field(fields, "location", &at)?, &format!("{at} location"))?;
        let comments = as_array(field(fields, "comments", &at)?, "comments")?;
        if comments.is_empty() || comments.len() > MAX_THREAD_COMMENTS {
            return Err(format!(
                "{at} must carry from 1 to {MAX_THREAD_COMMENTS} comments"
            ));
        }
        let comments = comments
            .iter()
            .enumerate()
            .map(|(number, comment)| {
                let at = format!("{at} comment {number}");
                comment_from(as_object(comment, &at)?, &at)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if comments[0].id() != root {
            return Err(format!("{at} does not begin with its root comment"));
        }
        threads.push(
            SharedThread::new(id, location, comments)
                .ok_or_else(|| format!("{at} has no comments"))?,
        );
    }

    let items = as_array(field(fields, "conversation", at)?, "conversation")?;
    if items.len() > MAX_CONVERSATION {
        return Err(format!(
            "the conversation carries {} items; at most {MAX_CONVERSATION} are accepted",
            items.len()
        ));
    }
    let mut conversation = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("conversation item {index}");
        let fields = as_object(item, &at)?;
        only(
            fields,
            &["kind", "state", "id", "author", "created_at", "body", "url"],
            &at,
        )?;
        let kind = match as_string(field(fields, "kind", &at)?, "kind")? {
            "comment" => ConversationKind::Comment,
            "summary" => ConversationKind::Summary {
                state: short_text(fields, "state", &at, 40)?,
            },
            other => {
                return Err(format!(
                    "{at} kind must be `comment` or `summary`, got {other:?}"
                ));
            }
        };
        conversation.push(ConversationItem::new(kind, comment_from(fields, &at)?));
    }

    let cut = as_object(field(fields, "truncated", at)?, "truncated")?;
    only(cut, &["threads", "conversation", "summaries"], "truncated")?;
    let truncated = Truncation {
        threads: flag(field(cut, "threads", "truncated")?, "threads")?,
        conversation: flag(field(cut, "conversation", "truncated")?, "conversation")?,
        summaries: flag(field(cut, "summaries", "truncated")?, "summaries")?,
    };
    Ok(ThreadSet::new(
        request.provider,
        review.clone(),
        threads,
        conversation,
        truncated,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_review::ReviewId;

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

    fn answer(generation: f64, provider: &str) -> Value {
        let comment = object(vec![
            ("id", string("1001")),
            ("author", string("grace")),
            ("created_at", string("2026-01-02T03:04:05Z")),
            ("body", string("Why?")),
        ]);
        let thread = object(vec![
            ("root", string("1001")),
            (
                "location",
                object(vec![
                    ("kind", string("file")),
                    ("path", string("src/lib.rs")),
                ]),
            ),
            ("comments", Value::Array(vec![comment])),
        ]);
        object(vec![
            ("schema", string(THREADS_SCHEMA)),
            ("request", Value::Number(generation)),
            ("provider", string(provider)),
            ("threads", Value::Array(vec![thread])),
            ("conversation", Value::Array(Vec::new())),
            (
                "truncated",
                object(vec![
                    ("threads", Value::Boolean(false)),
                    ("conversation", Value::Boolean(false)),
                    ("summaries", Value::Boolean(false)),
                ]),
            ),
        ])
    }

    #[test]
    fn a_discussion_for_another_generation_provider_or_operation_is_refused() {
        let review = ReviewId::new("github:octo/proofread#12");
        let request = Request {
            generation: 7,
            provider: "github",
            operation: Operation::Threads { review: &review },
        };
        let set = translate_threads(&answer(7., "github"), &request).expect("valid");
        assert_eq!((set.provider(), set.review()), ("github", &review));
        assert_eq!(set.threads()[0].id(), &ThreadId::new("github", "1001"));

        let error = translate_threads(&answer(6., "github"), &request).expect_err("refused");
        assert!(error.contains("generation 7 is current"), "{error}");
        let error = translate_threads(&answer(7., "gitlab"), &request).expect_err("refused");
        assert!(error.contains("another provider"), "{error}");
        let other = Request {
            operation: Operation::Other,
            ..request
        };
        let error = translate_threads(&answer(7., "github"), &other).expect_err("refused");
        assert_eq!(error, "a discussion answers only a request for one");
    }
}
