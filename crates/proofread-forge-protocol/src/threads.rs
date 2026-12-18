use proofread_comparison::Side;
use proofread_review_discussion::{
    ConversationItem, ConversationKind, LineAnchor, MAX_CONVERSATION, MAX_THREAD_COMMENTS,
    MAX_THREADS, SharedThread, ThreadId, ThreadLocation, ThreadSet, ThreadState, Truncation,
};

use crate::comment::{COMMENT_FIELDS, MAX_AUTHOR, MAX_COMMENT_ID, comment_from};
use crate::fields::{MAX_PATH, MAX_REVISION_ID, flag, identity, optional, short_text};
use crate::value::{
    Operation, Request, Value, as_array, as_object, as_string, describe, echo, field, listed, only,
};

pub(crate) const THREADS_SCHEMA: &str = "proofread.forge-threads/1";

const MAX_LINE: f64 = 10_000_000.;

fn line_number(value: &Value, at: &str) -> Result<usize, String> {
    match value {
        Value::Number(line)
            if line.is_finite() && line.fract() == 0. && *line >= 1. && *line <= MAX_LINE =>
        {
            Ok(*line as usize)
        }
        other => Err(format!(
            "{at} line must be a whole line number from 1, got {}",
            describe(other)
        )),
    }
}

fn anchor(value: &Value, at: &str) -> Result<LineAnchor, String> {
    let fields = as_object(value, at)?;
    only(fields, &["side", "start", "line", "revision"], at)?;
    let side = match as_string(field(fields, "side", at)?, "side")? {
        "original" => Side::Original,
        "modified" => Side::Modified,
        other => {
            return Err(format!(
                "{at} side must be `original` or `modified`, got {other:?}"
            ));
        }
    };
    let line = line_number(field(fields, "line", at)?, at)?;
    let start = optional(fields, "start")
        .map(|start| line_number(start, at))
        .transpose()?;
    let revision = identity(
        field(fields, "revision", at)?,
        "revision",
        at,
        MAX_REVISION_ID,
    )?;
    Ok(LineAnchor::new(side, line, revision).with_start(start))
}

pub(crate) fn state_from(value: &Value, at: &str) -> Result<ThreadState, String> {
    let fields = as_object(value, at)?;
    only(fields, &["handle", "resolved", "by", "may_change"], at)?;
    Ok(ThreadState {
        handle: crate::fields::handle(field(fields, "handle", at)?, at)?,
        resolved: flag(field(fields, "resolved", at)?, "resolved")?,
        by: optional(fields, "by")
            .map(|_| short_text(fields, "by", at, MAX_AUTHOR))
            .transpose()?,
        may_change: flag(field(fields, "may_change", at)?, "may_change")?,
    })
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

pub(crate) fn translate_threads(value: &Value, request: &Request) -> Result<ThreadSet, String> {
    let at = "the discussion";
    let fields = as_object(value, at)?;
    only(
        fields,
        &[
            "schema",
            "request",
            "provider",
            "author",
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
    let items = listed(field(fields, "threads", at)?, "threads")?;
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
        only(fields, &["root", "location", "comments", "state"], &at)?;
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
                let fields = as_object(comment, &at)?;
                only(fields, &COMMENT_FIELDS, &at)?;
                comment_from(fields, &at)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if comments[0].id() != root {
            return Err(format!("{at} does not begin with its root comment"));
        }
        let state = optional(fields, "state")
            .map(|state| state_from(state, &format!("{at} state")))
            .transpose()?;
        threads.push(
            SharedThread::new(id, location, comments)
                .ok_or_else(|| format!("{at} has no comments"))?
                .with_state(state),
        );
    }

    let items = listed(field(fields, "conversation", at)?, "conversation")?;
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
    let author = optional(fields, "author")
        .map(|_| short_text(fields, "author", at, MAX_AUTHOR))
        .transpose()?;
    Ok(ThreadSet::new(
        request.provider,
        review.clone(),
        threads,
        conversation,
        truncated,
    )
    .with_author(author))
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

    fn read(threads: &str) -> Result<ThreadSet, String> {
        let review = ReviewId::new("github:octo/proofread#12");
        let request = Request {
            generation: 7,
            provider: "github",
            operation: Operation::Threads { review: &review },
        };
        let Value::Object(mut fields) = answer(7., "github") else {
            unreachable!("the answer is an object");
        };
        for (name, value) in &mut fields {
            if name == "threads" {
                *value = string(threads);
            }
        }
        translate_threads(&Value::Object(fields), &request)
    }

    const ONE: &str = r#"[{
        "root": "1001",
        "location": {"kind": "line", "path": "src/lib.rs",
            "original": {"side": "modified", "start": 3, "line": 5, "revision": "abc"}},
        "state": {"handle": "PRRT_x", "resolved": true, "by": "ada", "may_change": false},
        "comments": [{"id": "1001", "author": "grace", "created_at": "2026-01-02T03:04:05Z",
            "body": "Why?", "handle": "MDI0OlB1bGxSZXF1ZXN0UmV2aWV3Q29tbWVudDM3NTc0NDQ3Ng==", "edited": true, "may_react": true,
            "reactions": [{"key": "HEART", "count": 2, "mine": true, "names": ["ada"]}]}]
    }]"#;

    #[test]
    fn threads_given_as_text_carry_their_state_lines_and_reactions() {
        let set = read(ONE).expect("valid");
        let thread = &set.threads()[0];
        assert_eq!(
            thread.state(),
            Some(&ThreadState {
                handle: "PRRT_x".to_owned(),
                resolved: true,
                by: Some("ada".to_owned()),
                may_change: false,
            })
        );
        let ThreadLocation::Line { original, .. } = thread.location() else {
            panic!("on a line");
        };
        assert_eq!((original.start(), original.line()), (Some(3), 5));
        let comment = thread.root();
        assert!(comment.is_edited() && comment.may_react());
        assert_eq!(
            comment.handle(),
            Some("MDI0OlB1bGxSZXF1ZXN0UmV2aWV3Q29tbWVudDM3NTc0NDQ3Ng==")
        );
        assert_eq!(comment.reactions()[0].names, ["ada"]);
    }

    #[test]
    fn threads_given_as_text_are_held_to_the_same_contract() {
        for (why, bad) in [
            ("not JSON", "[".to_owned()),
            ("not a list", "{}".to_owned()),
            ("an unknown field", ONE.replace("\"edited\"", "\"shouted\"")),
            ("no count", ONE.replace("\"count\": 2", "\"count\": 0")),
            ("a half state", ONE.replace("\"resolved\": true, ", "")),
            ("an unsafe name", ONE.replace("PRRT_x", "PRRT x")),
        ] {
            assert!(read(&bad).is_err(), "{why}");
        }
    }

    #[test]
    fn more_threads_than_the_runtime_has_field_names_for_fit_as_text() {
        let many: Vec<String> = (0..MAX_THREADS)
            .map(|id| {
                ONE.trim_matches(['[', ']'])
                    .replace("1001", &format!("{}", 5000 + id))
            })
            .collect();
        let set = read(&format!("[{}]", many.join(","))).expect("they fit");
        assert_eq!(set.threads().len(), MAX_THREADS);
    }
}
