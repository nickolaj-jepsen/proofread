use proofread_review::{ReviewId, Submission};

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
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub generation: u64,
    pub provider: &'a str,
    pub operation: Operation<'a>,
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
