use proofread_review::{ReviewId, Submission};

use crate::graphql::Act;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Boolean(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

/// The most values one answer carries, counting every value at every depth.
///
/// This is the script runtime's own bound on one answer.
pub const MAX_VALUES: usize = 4096;

/// The most bytes of text one answer carries, counting every string and every
/// field name; the script runtime's own bound, held like [`MAX_VALUES`].
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation<'a> {
    Waiting,
    Pull,
    Commits,
    Threads { review: &'a ReviewId },
    Reply { text: &'a str },
    Submit { submission: &'a Submission },
    Act(Act<'a>),
    Account,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub generation: u64,
    pub provider: &'a str,
    pub operation: Operation<'a>,
}

/// The answer's body as the JSON that is sent and checked: what is validated
/// is what goes out (a field a provider names twice is the one that is sent).
pub(crate) fn to_json(value: &Value) -> serde_json::Value {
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

pub(crate) fn echo(fields: &[(String, Value)], request: &Request, at: &str) -> Result<(), String> {
    match field(fields, "request", at)? {
        Value::Number(value)
            if value.is_finite() && value.fract() == 0. && *value as u64 == request.generation => {}
        other => {
            return Err(format!(
                "{at} answers {}, but generation {} is current",
                describe(other),
                request.generation
            ));
        }
    }
    let provider = as_string(field(fields, "provider", at)?, "provider")?;
    if provider != request.provider {
        return Err(format!(
            "{at} belongs to another provider (`{provider}`, not `{}`)",
            request.provider
        ));
    }
    Ok(())
}

/// The values of a field that carries a long list as JSON text, or the list
/// itself. The script runtime lets one answer hold 1024 field names in all,
/// which some fifty threads of one comment reach.
pub(crate) fn listed<'a>(
    value: &'a Value,
    at: &str,
) -> Result<std::borrow::Cow<'a, [Value]>, String> {
    let Value::String(text) = value else {
        return as_array(value, at).map(std::borrow::Cow::Borrowed);
    };
    let read: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("{at} is not JSON: {error}"))?;
    match of_json(read) {
        Value::Array(values) => Ok(std::borrow::Cow::Owned(values)),
        other => Err(format!("{at} must be an array, got {}", describe(&other))),
    }
}

fn of_json(value: serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(value) => Value::Boolean(value),
        serde_json::Value::Number(value) => Value::Number(value.as_f64().unwrap_or(f64::NAN)),
        serde_json::Value::String(value) => Value::String(value),
        serde_json::Value::Array(values) => Value::Array(values.into_iter().map(of_json).collect()),
        serde_json::Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name, of_json(value)))
                .collect(),
        ),
    }
}

pub(crate) fn as_object<'a>(value: &'a Value, at: &str) -> Result<&'a [(String, Value)], String> {
    match value {
        Value::Object(fields) => Ok(fields.as_slice()),
        other => Err(format!("{at} must be an object, got {}", describe(other))),
    }
}

pub(crate) fn as_array<'a>(value: &'a Value, at: &str) -> Result<&'a [Value], String> {
    match value {
        Value::Array(values) => Ok(values.as_slice()),
        other => Err(format!("{at} must be an array, got {}", describe(other))),
    }
}

pub(crate) fn as_string<'a>(value: &'a Value, at: &str) -> Result<&'a str, String> {
    match value {
        Value::String(value) => Ok(value.as_str()),
        other => Err(format!("{at} must be a string, got {}", describe(other))),
    }
}

pub(crate) fn only(fields: &[(String, Value)], allowed: &[&str], at: &str) -> Result<(), String> {
    for (name, _) in fields {
        if !allowed.contains(&name.as_str()) {
            return Err(format!("{at} has unknown field `{name}`"));
        }
    }
    Ok(())
}

pub(crate) fn field<'a>(
    fields: &'a [(String, Value)],
    name: &str,
    at: &str,
) -> Result<&'a Value, String> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .ok_or_else(|| format!("{at} is missing `{name}`"))
}

pub(crate) fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Boolean(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}
