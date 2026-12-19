use crate::fields::short_text;
use crate::value::{Operation, Request, Value, as_object, echo, only};

pub const ACCOUNT_SCHEMA: &str = "proofread.forge-account/1";

const MAX_LOGIN: usize = 100;

/// Whom the forge said a token belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    login: String,
}

impl Account {
    pub fn login(&self) -> &str {
        &self.login
    }
}

pub fn translate_account(value: &Value, request: &Request) -> Result<Account, String> {
    let at = "the account";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "login"], at)?;
    echo(fields, request, at)?;
    if request.operation != Operation::Account {
        return Err("an account answers only a request for it".to_owned());
    }
    let login = short_text(fields, "login", at, MAX_LOGIN)?;
    Ok(Account { login })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(login: Value) -> Value {
        Value::Object(
            [
                ("schema", Value::String(ACCOUNT_SCHEMA.to_owned())),
                ("request", Value::Number(7.)),
                ("provider", Value::String("github".to_owned())),
                ("login", login),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
        )
    }

    const REQUEST: Request = Request {
        generation: 7,
        provider: "github",
        operation: Operation::Account,
    };

    #[test]
    fn an_account_is_the_login_the_forge_named() {
        let account =
            translate_account(&answer(Value::String("grace".to_owned())), &REQUEST).unwrap();
        assert_eq!(account.login(), "grace");
    }

    #[test]
    fn an_account_without_a_printable_login_or_for_another_request_is_refused() {
        for login in [
            Value::Null,
            Value::String(String::new()),
            Value::String("a\nb".to_owned()),
            Value::String("a".repeat(MAX_LOGIN + 1)),
        ] {
            assert!(translate_account(&answer(login), &REQUEST).is_err());
        }
        let login = || Value::String("grace".to_owned());
        for request in [
            Request {
                generation: 8,
                ..REQUEST
            },
            Request {
                operation: Operation::Waiting,
                ..REQUEST
            },
        ] {
            assert!(translate_account(&answer(login()), &request).is_err());
        }
    }
}
