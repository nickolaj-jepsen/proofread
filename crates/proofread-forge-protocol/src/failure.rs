//! Why a provider cannot supply what it was asked for.
//!
//! `proofread.forge-failure/1`: `{schema, request, provider, kind, message}`,
//! with `kind` one of `account-required`, `account-rejected`, `not-found`,
//! `unavailable`, `too-large` or `failed`, and `message` printable text of at
//! most 600 characters.

use crate::fields::text;
use crate::value::{Request, Value, as_object, as_string, echo, field, only};

/// The schema of an answer that says why the provider cannot supply a review.
pub(crate) const FAILURE_SCHEMA: &str = "proofread.forge-failure/1";

/// The longest failure message a provider may supply.
const MAX_FAILURE_MESSAGE: usize = 600;

/// Why a request ended without reviews, in terms a reviewer acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeFailureKind {
    /// The forge will not show this without an account the reviewer connects.
    AccountRequired,
    /// The forge refused the connected account.
    AccountRejected,
    /// The forge has no such review.
    NotFound,
    /// The forge could not be reached, or answered with a server error.
    Unreachable,
    /// The review cannot be opened in full because it is too large: it has more
    /// files than a review can carry (or than the forge lists), or the forge's
    /// comparison of it, with the text of every change, is larger than can be
    /// read in one go. The provider's message says which, and gives the limit
    /// and the file count when it is the files.
    TooLarge,
    /// Anything else, with the provider's or the host's own message.
    Other,
}

impl ForgeFailureKind {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "account-required" => Some(Self::AccountRequired),
            "account-rejected" => Some(Self::AccountRejected),
            "not-found" => Some(Self::NotFound),
            "unavailable" => Some(Self::Unreachable),
            "too-large" => Some(Self::TooLarge),
            "failed" => Some(Self::Other),
            _ => None,
        }
    }
}

/// A request's failure: its kind and the message that explains it.
///
/// A provider's failure is read by [`translate_failure`], which bounds its
/// message; the host states its own failures (a service it could not reach,
/// an answer it refused) with [`ForgeFailure::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeFailure {
    kind: ForgeFailureKind,
    message: String,
}

impl ForgeFailure {
    /// A failure the host states in its own words.
    pub fn new(kind: ForgeFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// A failure with no more specific kind.
    pub fn other(message: impl Into<String>) -> Self {
        Self::new(ForgeFailureKind::Other, message)
    }

    /// What kind of failure this is.
    pub fn kind(&self) -> ForgeFailureKind {
        self.kind
    }

    /// The explanation, from the provider or the host.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Reads a provider's failure; the answer must echo `request`'s generation and
/// provider.
pub(crate) fn translate_failure(value: &Value, request: &Request) -> Result<ForgeFailure, String> {
    let fields = as_object(value, "the failure")?;
    only(
        fields,
        &["schema", "request", "provider", "kind", "message"],
        "the failure",
    )?;
    echo(fields, request, "the failure")?;
    let kind = as_string(field(fields, "kind", "the failure")?, "kind")?;
    let kind = ForgeFailureKind::parse(kind)
        .ok_or_else(|| format!("the failure kind `{kind}` is not one this contract names"))?;
    let message = text(
        field(fields, "message", "the failure")?,
        "message",
        "the failure",
        MAX_FAILURE_MESSAGE,
    )?;
    Ok(ForgeFailure::new(kind, message))
}
