use crate::value::{Value, as_string, describe, field};

pub(crate) const MAX_REVISION_NAME: usize = 120;

pub const MAX_REVISION_ID: usize = 64;

pub(crate) const MAX_PATH: usize = 200;

pub(crate) const MAX_HANDLE: usize = 200;

pub(crate) const MAX_REACTION_KEY: usize = 40;

const MAX_REQUEST_PATH: usize = 2048;

const MAX_ACCEPT: usize = 128;

const MAX_BODY: usize = 8_000;

pub(crate) fn identity(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.chars().count() > max || !is_identity(value) {
        return Err(format!(
            "{at} {name} must be a bounded identity (letters, digits, `.`, `-`, `_`, `:`, \
             `@`, `/`, `#`, `+`); got {value:?}"
        ));
    }
    Ok(value.to_owned())
}

pub(crate) fn text(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable string"
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn is_identity(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '.' | '-' | '_' | ':' | '@' | '/' | '#' | '+')
        })
        && value
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
}

/// A forge's own name of an object. GitHub's older ones are padded base64.
pub(crate) fn handle(value: &Value, at: &str) -> Result<String, String> {
    let value = as_string(value, &format!("{at} handle"))?;
    if value.chars().count() > MAX_HANDLE || !is_identity(value.trim_end_matches('=')) {
        return Err(format!(
            "{at} handle must be a bounded identity of at most {MAX_HANDLE} characters"
        ));
    }
    Ok(value.to_owned())
}

pub(crate) fn optional<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .filter(|value| !matches!(value, Value::Null))
}

pub(crate) fn short_text(
    fields: &[(String, Value)],
    name: &str,
    at: &str,
    max: usize,
) -> Result<String, String> {
    let value = as_string(field(fields, name, at)?, &format!("{at} {name}"))?;
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable string"
        ));
    }
    Ok(value.to_owned())
}

pub(crate) fn flag(value: &Value, name: &str) -> Result<bool, String> {
    match value {
        Value::Boolean(flag) => Ok(*flag),
        other => Err(format!(
            "`{name}` must be a boolean, got {}",
            describe(other)
        )),
    }
}

pub(crate) fn one_line(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable line"
        ));
    }
    Ok(value.to_owned())
}

pub(crate) fn body_text(value: &Value, at: &str) -> Result<String, String> {
    let value = as_string(value, &format!("{at} body"))?;
    if value.chars().count() > MAX_BODY
        || value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t' | '\r'))
    {
        return Err(format!(
            "{at} body must be text of at most {MAX_BODY} characters with no control characters"
        ));
    }
    Ok(value.replace("\r\n", "\n"))
}

pub(crate) fn is_media_type(accept: &str) -> bool {
    !accept.is_empty()
        && accept.len() <= MAX_ACCEPT
        && accept.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '/' | '+' | '.' | ';' | '=' | ',' | '-' | '_' | ' ' | '*'
                )
        })
}

pub(crate) fn validate_path(path: &str) -> Result<(), String> {
    if path.len() > MAX_REQUEST_PATH {
        return Err("the path is too long".to_owned());
    }
    if !path.starts_with('/') || path.starts_with("//") {
        return Err("a path must start with a single `/`".to_owned());
    }
    if path
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '\\' | '#' | '@'))
    {
        return Err("a path may not contain whitespace, `\\`, `#`, `@` or controls".to_owned());
    }
    let route = path.split('?').next().unwrap_or_default();
    if route.split('/').any(|segment| {
        let lowered = segment.to_ascii_lowercase();
        segment == ".."
            || segment == "."
            || lowered == "%2e%2e"
            || lowered == "%2e"
            || lowered.contains("%2f")
    }) {
        return Err("a path may not contain `.`/`..` segments or encoded slashes".to_owned());
    }
    Ok(())
}
