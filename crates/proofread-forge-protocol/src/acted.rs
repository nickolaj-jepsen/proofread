use proofread_review_discussion::{Reaction, ThreadState};

use crate::comment::reactions_from;
use crate::threads::state_from;
use crate::value::{Request, Value, as_object, echo, field, only};

pub(crate) const ACTED_SCHEMA: &str = "proofread.forge-acted/1";

/// What the forge said a thread or a comment is after a change to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Acted {
    State(ThreadState),
    Reactions(Vec<Reaction>),
}

pub(crate) fn translate_acted(value: &Value, request: &Request) -> Result<Acted, String> {
    let at = "the change's answer";
    let fields = as_object(value, at)?;
    only(
        fields,
        &["schema", "request", "provider", "state", "reactions"],
        at,
    )?;
    echo(fields, request, at)?;
    let has = |name: &str| fields.iter().any(|(key, _)| key == name);
    match (has("state"), has("reactions")) {
        (true, false) => state_from(field(fields, "state", at)?, "state").map(Acted::State),
        (false, true) => {
            reactions_from(field(fields, "reactions", at)?, "reactions").map(Acted::Reactions)
        }
        _ => Err(format!("{at} must carry one of `state` and `reactions`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Operation;

    fn answer(fields: Vec<(&str, Value)>) -> Value {
        let mut all = vec![
            ("schema", Value::String(ACTED_SCHEMA.to_owned())),
            ("request", Value::Number(7.)),
            ("provider", Value::String("github".to_owned())),
        ];
        all.extend(fields);
        Value::Object(
            all.into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn state() -> Value {
        Value::Object(vec![
            ("handle".to_owned(), Value::String("T1".to_owned())),
            ("resolved".to_owned(), Value::Boolean(true)),
            ("by".to_owned(), Value::String("grace".to_owned())),
            ("may_change".to_owned(), Value::Boolean(true)),
        ])
    }

    #[test]
    fn a_change_is_answered_with_what_the_thread_or_the_comment_is_now() {
        let request = Request {
            generation: 7,
            provider: "github",
            operation: Operation::Other,
        };
        let read = |fields| translate_acted(&answer(fields), &request);
        assert!(matches!(
            read(vec![("state", state())]),
            Ok(Acted::State(ThreadState { resolved: true, .. }))
        ));
        assert_eq!(
            read(vec![("reactions", Value::Array(Vec::new()))]),
            Ok(Acted::Reactions(Vec::new()))
        );
        assert!(read(Vec::new()).is_err(), "nothing said");
        assert!(
            read(vec![
                ("state", state()),
                ("reactions", Value::Array(Vec::new()))
            ])
            .is_err(),
            "one change, one answer"
        );
        let stale = Request {
            generation: 6,
            ..request
        };
        assert!(translate_acted(&answer(vec![("state", state())]), &stale).is_err());
    }
}
