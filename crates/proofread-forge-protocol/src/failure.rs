use crate::fields::text;
use crate::value::{Request, Value, as_object, as_string, echo, field, only};

pub(crate) const FAILURE_SCHEMA: &str = "proofread.forge-failure/1";

const MAX_FAILURE_MESSAGE: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeFailureKind {
    AccountRequired,
    /// The forge does not take the token at all.
    AccountRejected,
    /// The forge knows the token and refuses it this: an organisation has not
    /// approved it, or it lacks a permission. The message says which.
    AccountLimited,
    NotFound,
    Unreachable,
    TooLarge,
    Other,
}

impl ForgeFailureKind {
    /// Whether another account, or more access for this one, is what helps.
    pub fn is_about_the_account(self) -> bool {
        matches!(
            self,
            Self::AccountRequired | Self::AccountRejected | Self::AccountLimited
        )
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "account-required" => Some(Self::AccountRequired),
            "account-rejected" => Some(Self::AccountRejected),
            "account-limited" => Some(Self::AccountLimited),
            "not-found" => Some(Self::NotFound),
            "unavailable" => Some(Self::Unreachable),
            "too-large" => Some(Self::TooLarge),
            "failed" => Some(Self::Other),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeFailure {
    kind: ForgeFailureKind,
    message: String,
}

impl ForgeFailure {
    pub fn new(kind: ForgeFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(ForgeFailureKind::Other, message)
    }

    pub fn kind(&self) -> ForgeFailureKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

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
