//! Reading one field of a provider's answer: the bounded text and identities
//! the answer families share.

use crate::value::{Value, as_string};

/// The longest name of a revision (a branch, a tag) an answer may carry.
pub const MAX_REVISION_NAME: usize = 120;

/// The longest id of a revision or a commit an answer may carry.
pub const MAX_REVISION_ID: usize = 64;

/// A bounded identity: letters, digits and a few separators, starting with a
/// letter or digit.
pub fn identity(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.chars().count() > max || !is_identity(value) {
        return Err(format!(
            "{at} {name} must be a bounded identity (letters, digits, `.`, `-`, `_`, `:`, \
             `@`, `/`, `#`, `+`); got {value:?}"
        ));
    }
    Ok(value.to_owned())
}

/// Printable text of at most `max` characters, trimmed, that is not empty.
pub fn text(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable string"
        ));
    }
    Ok(trimmed.to_owned())
}

/// Whether `value` is an identity this contract carries.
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
