//! Why a Git read could not be completed, stated for the user.

use std::fmt;

/// A readable explanation of a failed Git read.
///
/// The message names what failed in Git's own terms and never claims a state
/// the repository is not in; the workspace shows it beside the history or
/// comparison it belongs to.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Problem(String);

impl Problem {
    /// A problem in the user's terms. Callers that read on this adapter's
    /// behalf, such as a helper on another host, state their own failures
    /// through it.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// The message the workspace shows.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
