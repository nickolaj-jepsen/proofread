//! The open pull request of one branch.
//!
//! **`pull`** is the provider's operation for finding the pull request a
//! branch is the head of. Asked for a `repository` (the repository's web
//! address, with no credential in it) and a `branch` (a branch name, which is
//! untrusted text), a provider answers with fetches the host makes with the
//! account when there is one, and finally with `proofread.forge-branch-pull/1`.
//!
//! # Wire shape
//!
//! `{schema, request, provider, pull}` where `pull` is `null` (no open pull
//! request has that head) or the waiting list's row `[url, number, title,
//! author]`, read as it is there (see `translate_waiting`). A provider that
//! finds several answers with the one it judges to be the branch's. It may add
//! `head`, the full id of the pull request's head commit (40 to 64 hex
//! digits), which lets the commit menu say when the local branch differs.

use crate::value::{Operation, Request, Value, as_object, as_string, echo, field, only};
use crate::waiting::{WaitingReview, translate_row};

/// The schema of a provider's answer with a branch's open pull request.
pub const BRANCH_PULL_SCHEMA: &str = "proofread.forge-branch-pull/1";

/// What the provider found for a branch: its open pull request, or none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPull {
    pull: Option<WaitingReview>,
    head: Option<String>,
}

impl BranchPull {
    /// The open pull request, if the branch has one.
    pub fn pull(&self) -> Option<&WaitingReview> {
        self.pull.as_ref()
    }

    /// The full id of the pull request's head commit, when the provider said.
    pub fn head(&self) -> Option<&str> {
        self.head.as_deref()
    }
}

/// Reads a provider's answer with a branch's open pull request.
///
/// The answer must echo `request`'s generation and provider and answer a
/// request for a branch's pull request; a row that breaks the contract is
/// refused with a message naming where.
pub fn translate_branch_pull(value: &Value, request: &Request) -> Result<BranchPull, String> {
    let at = "the branch's pull request";
    let fields = as_object(value, at)?;
    only(
        fields,
        &["schema", "request", "provider", "pull", "head"],
        at,
    )?;
    echo(fields, request, at)?;
    if request.operation != Operation::Pull {
        return Err("a branch's pull request answers only a request for it".to_owned());
    }
    let pull = match field(fields, "pull", at)? {
        Value::Null => None,
        row => Some(translate_row(row, "the pull request")?),
    };
    let head = match fields.iter().find(|(name, _)| name == "head") {
        None | Some((_, Value::Null)) => None,
        Some((_, value)) => {
            let id = as_string(value, "the pull request's head")?;
            if !(40..=64).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("the pull request's head must be a full commit id".to_owned());
            }
            Some(id.to_ascii_lowercase())
        }
    };
    Ok(BranchPull { pull, head })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn request() -> Request<'static> {
        Request {
            generation: 7,
            provider: "github",
            operation: Operation::Pull,
        }
    }

    fn row() -> Value {
        Value::Array(vec![
            string("https://github.com/octo/proofread/pull/12"),
            Value::Number(12.),
            string("Add the reader"),
            string("ada"),
        ])
    }

    fn answer(pull: Value) -> Value {
        Value::Object(vec![
            ("schema".to_owned(), string(BRANCH_PULL_SCHEMA)),
            ("request".to_owned(), Value::Number(7.)),
            ("provider".to_owned(), string("github")),
            ("pull".to_owned(), pull),
        ])
    }

    #[test]
    fn a_row_is_the_pull_request_of_a_branch_and_null_is_none() {
        let found = translate_branch_pull(&answer(row()), &request()).unwrap();
        let pull = found.pull().expect("a pull request");
        assert_eq!(pull.url(), "https://github.com/octo/proofread/pull/12");
        assert_eq!(pull.number(), 12);
        assert_eq!(pull.title(), "Add the reader");
        assert_eq!(pull.author(), "ada");
        assert_eq!(
            translate_branch_pull(&answer(Value::Null), &request())
                .unwrap()
                .pull(),
            None
        );
    }

    #[test]
    fn the_head_is_optional_and_a_full_commit_id() {
        let with = |head: Value| {
            let mut value = answer(row());
            if let Value::Object(fields) = &mut value {
                fields.push(("head".to_owned(), head));
            }
            translate_branch_pull(&value, &request())
        };
        let id = "2CA8E90".repeat(5) + "abcde";
        assert_eq!(id.len(), 40);
        assert_eq!(
            with(string(&id)).unwrap().head(),
            Some(id.to_ascii_lowercase().as_str())
        );
        assert_eq!(with(Value::Null).unwrap().head(), None);
        assert_eq!(
            translate_branch_pull(&answer(row()), &request())
                .unwrap()
                .head(),
            None
        );
        assert!(with(string("2ca8e90")).is_err(), "not a full id");
        assert!(with(string(&"g".repeat(40))).is_err(), "not hex");
        assert!(with(Value::Number(1.)).is_err());
    }

    #[test]
    fn what_breaks_the_contract_is_refused() {
        let bad = |pull: Value| translate_branch_pull(&answer(pull), &request()).unwrap_err();
        // A credential in the address, a short row, a bad number, a list of rows.
        assert!(
            bad(Value::Array(vec![
                string("https://user:secret@github.com/octo/proofread/pull/12"),
                Value::Number(12.),
                string("t"),
                string("a"),
            ]))
            .contains("no credential")
        );
        assert!(bad(Value::Array(vec![string("x")])).contains("four values"));
        assert!(bad(Value::Array(vec![row()])).contains("four values"));
        assert!(
            bad(Value::Array(vec![
                string("https://github.com/octo/proofread/pull/12"),
                Value::Number(0.),
                string("t"),
                string("a"),
            ]))
            .contains("number")
        );
        assert!(bad(string("nope")).contains("must be a row of four values"));
        // An unknown field, another generation, another provider, no `pull`.
        let mut extra = answer(Value::Null);
        if let Value::Object(fields) = &mut extra {
            fields.push(("more".to_owned(), Value::Null));
        }
        assert!(translate_branch_pull(&extra, &request()).is_err());
        let mut other = request();
        other.generation = 8;
        assert!(translate_branch_pull(&answer(Value::Null), &other).is_err());
        other = request();
        other.provider = "gitlab";
        assert!(translate_branch_pull(&answer(Value::Null), &other).is_err());
        let missing = Value::Object(vec![
            ("schema".to_owned(), string(BRANCH_PULL_SCHEMA)),
            ("request".to_owned(), Value::Number(7.)),
            ("provider".to_owned(), string("github")),
        ]);
        assert!(translate_branch_pull(&missing, &request()).is_err());
    }

    #[test]
    fn it_answers_only_a_request_for_a_branch_pull_request() {
        let mut other = request();
        other.operation = Operation::Waiting;
        let error = translate_branch_pull(&answer(Value::Null), &other).unwrap_err();
        assert!(error.contains("branch"), "{error}");
    }
}
