//! The pull requests waiting for the reviewer's review in one repository.
//!
//! **`list`** is the provider's operation for what it can list. Asked for a
//! `repository` (the repository's web address, with no credential in it), a
//! provider answers with the reviews of that repository whose review is
//! requested from the connected account. Asked for nothing, it lists a source
//! the reviewer browses, as before. Like every other operation it cannot reach
//! the network and never sees an account token: it answers with fetches (the
//! host makes them with the account when there is one) and finally with
//! `proofread.forge-waiting/1`.
//!
//! # Wire shape
//!
//! `{schema, request, provider, waiting: [row]}` where a row is
//! `[url, number, title, author]`: the pull request's web address (the address
//! the reviewer would open it from), its number, its title (one line) and the
//! login of its author. A row, not an object, because the script runtime
//! returns at most 4096 values and 1024 object keys in one answer. At most
//! [`MAX_WAITING`] rows are accepted; a provider that has more lists the ones it
//! read.

use crate::value::{
    Operation, Request, Value, as_array, as_object, as_string, describe, echo, field, only,
};

/// The schema of a provider's answer with the reviews waiting for the reviewer.
pub const WAITING_SCHEMA: &str = "proofread.forge-waiting/1";

/// The most waiting reviews one answer may carry.
pub const MAX_WAITING: usize = 50;

const MAX_WAITING_URL: usize = 300;
const MAX_WAITING_TITLE: usize = 200;
const MAX_WAITING_AUTHOR: usize = 100;
const MAX_NUMBER: f64 = 1_000_000_000.;

/// One review waiting for the reviewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingReview {
    url: String,
    number: u64,
    title: String,
    author: String,
}

impl WaitingReview {
    /// The address the review opens from.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The review's number in its repository.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The review's title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The login of the review's author.
    pub fn author(&self) -> &str {
        &self.author
    }
}

/// What the provider listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingList {
    reviews: Vec<WaitingReview>,
}

impl WaitingList {
    /// The reviews, in the provider's order.
    pub fn reviews(&self) -> &[WaitingReview] {
        &self.reviews
    }
}

fn line(value: &Value, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable line"
        ));
    }
    Ok(value.to_owned())
}

/// Reads a provider's answer with the reviews waiting for the reviewer.
///
/// The answer must echo `request`'s generation and provider and answer a
/// request for waiting reviews. Every row is checked and nothing is
/// truncated: a value that breaks the contract is refused with a message
/// naming where.
pub fn translate_waiting(value: &Value, request: &Request) -> Result<WaitingList, String> {
    let at = "the waiting reviews";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "waiting"], at)?;
    echo(fields, request, at)?;
    if request.operation != Operation::Waiting {
        return Err("a list of waiting reviews answers only a request for them".to_owned());
    }
    let items = as_array(field(fields, "waiting", at)?, "waiting")?;
    if items.len() > MAX_WAITING {
        return Err(format!(
            "the waiting reviews carry {} rows; at most {MAX_WAITING} are accepted",
            items.len()
        ));
    }
    let mut reviews: Vec<WaitingReview> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let at = format!("waiting review {index}");
        let Value::Array(cells) = item else {
            return Err(format!(
                "{at} must be a row of four values, got {}",
                describe(item)
            ));
        };
        let [url, number, title, author] = cells.as_slice() else {
            return Err(format!(
                "{at} must be a row of four values (url, number, title, author); got {}",
                cells.len()
            ));
        };
        let url = as_string(url, &format!("{at} url"))?;
        let parsed = url::Url::parse(url).ok().filter(|parsed| {
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
        });
        if parsed.is_none()
            || url.chars().count() > MAX_WAITING_URL
            || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(format!(
                "{at} url must be a plain web address with no credential in it"
            ));
        }
        if reviews.iter().any(|review| review.url == url) {
            return Err(format!("{at} repeats the address `{url}`"));
        }
        let number = match number {
            Value::Number(number)
                if number.is_finite()
                    && number.fract() == 0.
                    && *number >= 1.
                    && *number <= MAX_NUMBER =>
            {
                *number as u64
            }
            other => {
                return Err(format!(
                    "{at} number must be a whole number of at least 1, got {}",
                    describe(other)
                ));
            }
        };
        reviews.push(WaitingReview {
            url: url.to_owned(),
            number,
            title: line(title, "title", &at, MAX_WAITING_TITLE)?,
            author: line(author, "author", &at, MAX_WAITING_AUTHOR)?,
        });
    }
    Ok(WaitingList { reviews })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(value: &str) -> Value {
        Value::String(value.to_owned())
    }

    fn number(value: f64) -> Value {
        Value::Number(value)
    }

    fn array(values: Vec<Value>) -> Value {
        Value::Array(values)
    }

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn request() -> Request<'static> {
        Request {
            generation: 5,
            provider: "github",
            operation: Operation::Waiting,
        }
    }

    fn row(index: u64) -> Value {
        array(vec![
            string(&format!(
                "https://github.com/octo/proofread/pull/{}",
                index + 1
            )),
            number((index + 1) as f64),
            string(&format!("Change number {index}")),
            string("ada"),
        ])
    }

    fn answer(rows: Vec<Value>) -> Value {
        object(vec![
            ("schema", string(WAITING_SCHEMA)),
            ("request", number(5.)),
            ("provider", string("github")),
            ("waiting", array(rows)),
        ])
    }

    fn translated(value: &Value) -> Result<WaitingList, String> {
        translate_waiting(value, &request())
    }

    #[test]
    fn waiting_reviews_arrive_with_their_address_number_title_and_author() {
        let list = translated(&answer(vec![row(0), row(1)])).expect("a valid list");
        let reviews = list.reviews();
        assert_eq!(reviews.len(), 2);
        assert_eq!(reviews[0].url(), "https://github.com/octo/proofread/pull/1");
        assert_eq!(reviews[0].number(), 1);
        assert_eq!(reviews[0].title(), "Change number 0");
        assert_eq!(reviews[0].author(), "ada");
        assert!(
            translated(&answer(vec![]))
                .expect("none waiting")
                .reviews()
                .is_empty()
        );
    }

    #[test]
    fn a_list_that_breaks_the_contract_is_refused_with_its_place() {
        let refused = |value: Value, needle: &str| {
            let error = translated(&value).expect_err("refused");
            assert!(error.contains(needle), "{needle}: {error}");
        };
        let with = |index: usize, value: Value| {
            let Value::Array(mut cells) = row(0) else {
                unreachable!()
            };
            cells[index] = value;
            answer(vec![array(cells)])
        };
        refused(answer(vec![string("not a row")]), "row of four");
        refused(answer(vec![array(vec![string("x")])]), "row of four");
        refused(answer(vec![row(0), row(0)]), "repeats");
        refused(
            with(0, string("ftp://github.com/o/r/pull/1")),
            "web address",
        );
        refused(
            with(0, string("https://github.com/o/r/pull/1 x")),
            "web address",
        );
        refused(
            with(0, string("https://user:secret@github.com/o/r/pull/1")),
            "credential",
        );
        refused(with(1, number(0.)), "number");
        refused(with(1, number(1.5)), "number");
        refused(with(1, string("12")), "number");
        refused(with(2, string("")), "title");
        refused(with(2, string("two\nlines")), "title");
        refused(with(3, string("")), "author");
        refused(
            answer((0..MAX_WAITING as u64 + 1).map(row).collect()),
            "at most",
        );
        let mut extra = answer(vec![row(0)]);
        if let Value::Object(fields) = &mut extra {
            fields.push(("extra".to_owned(), number(1.)));
        }
        refused(extra, "extra");
        assert!(translated(&answer((0..MAX_WAITING as u64).map(row).collect())).is_ok());
    }

    #[test]
    fn a_list_answers_only_the_request_it_echoes() {
        let refused = |request: Request, needle: &str| {
            let error = translate_waiting(&answer(vec![row(0)]), &request).expect_err("refused");
            assert!(error.contains(needle), "{needle}: {error}");
        };
        refused(
            Request {
                generation: 6,
                ..request()
            },
            "generation 6 is current",
        );
        refused(
            Request {
                provider: "gitlab",
                ..request()
            },
            "another provider",
        );
        refused(
            Request {
                operation: Operation::Other,
                ..request()
            },
            "only a request for them",
        );
    }
}
