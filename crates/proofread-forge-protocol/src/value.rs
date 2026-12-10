//! The plain data an answer is read from, and the request it must answer.

use proofread_review::{ReviewId, Submission};

/// One value of a provider's answer: the shapes a script can return, and
/// nothing else.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Boolean(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    /// The fields in the order the provider gave them.
    Object(Vec<(String, Value)>),
}

/// The most values one answer carries, counting every value at every depth.
///
/// This is the script runtime's own bound on one answer. A host converting
/// an answer to [`Value`] stops at it, so no conversion copies more than an
/// answer can hold before the answer's own limits are read.
pub const MAX_VALUES: usize = 4096;

/// The most bytes of text one answer carries, counting every string and every
/// field name; the script runtime's own bound, held like [`MAX_VALUES`].
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// What the request asked the provider to do, as far as reading its answer
/// needs to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation<'a> {
    /// The reviews of one repository that wait for the reviewer.
    Waiting,
    /// The open pull request of one branch.
    Pull,
    /// The commits of an opened review.
    Commits,
    /// The discussion of the opened review `review`.
    Threads { review: &'a ReviewId },
    /// A reply with the reviewer's `text`, which the write must carry.
    Reply { text: &'a str },
    /// A submission of the reviewer's selected findings, which the write must
    /// carry as it was asked.
    Submit { submission: &'a Submission },
    /// Any other request: an answer to it is read without a check of what it
    /// asked.
    Other,
}

/// The request an answer must answer: its generation, the provider it was
/// made of, and what it asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub generation: u64,
    pub provider: &'a str,
    pub operation: Operation<'a>,
}

/// Checks that an answer names the request's generation and provider.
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

/// `value`'s fields, or why it is not an object; `at` names where it was.
pub(crate) fn as_object<'a>(value: &'a Value, at: &str) -> Result<&'a [(String, Value)], String> {
    match value {
        Value::Object(fields) => Ok(fields.as_slice()),
        other => Err(format!("{at} must be an object, got {}", describe(other))),
    }
}

/// `value`'s items, or why it is not an array.
pub(crate) fn as_array<'a>(value: &'a Value, at: &str) -> Result<&'a [Value], String> {
    match value {
        Value::Array(values) => Ok(values.as_slice()),
        other => Err(format!("{at} must be an array, got {}", describe(other))),
    }
}

/// `value`'s text, or why it is not a string.
pub(crate) fn as_string<'a>(value: &'a Value, at: &str) -> Result<&'a str, String> {
    match value {
        Value::String(value) => Ok(value.as_str()),
        other => Err(format!("{at} must be a string, got {}", describe(other))),
    }
}

/// Refuses a field whose name is not `allowed`.
pub(crate) fn only(fields: &[(String, Value)], allowed: &[&str], at: &str) -> Result<(), String> {
    for (name, _) in fields {
        if !allowed.contains(&name.as_str()) {
            return Err(format!("{at} has unknown field `{name}`"));
        }
    }
    Ok(())
}

/// The field `name`, which must be present (it may be null).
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

/// What kind of value `value` is, as a refusal names it.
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
