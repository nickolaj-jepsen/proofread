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

use super::discussion::{Job, Slot};
use super::*;

/// The schema of a provider's answer with the reviews waiting for the reviewer.
pub(crate) const WAITING_SCHEMA: &str = "proofread.forge-waiting/1";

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

/// Where the read of one repository's waiting reviews stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeWaiting {
    /// The reviews are being read.
    Loading,
    /// The reviews the provider listed.
    Loaded(WaitingList),
    /// They could not be read, and why.
    Failed(ForgeFailure),
}

/// The read of the waiting reviews, and which provider and repository it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingRead {
    pub(super) provider: String,
    pub(super) repository: String,
    pub(super) state: ForgeWaiting,
}

impl WaitingRead {
    /// The provider that was asked.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// The repository it was asked about, as it was sent.
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// Where the read stands.
    pub fn state(&self) -> &ForgeWaiting {
        &self.state
    }
}

fn line(value: &ComponentDataValue, name: &str, at: &str, max: usize) -> Result<String, String> {
    let value = as_string(value, &format!("{at} {name}"))?;
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} {name} must be a non-empty, at most {max}-character printable line"
        ));
    }
    Ok(value.to_owned())
}

/// Reads a provider's answer with the reviews waiting for the reviewer.
pub(crate) fn translate_waiting(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<Answer, String> {
    let at = "the waiting reviews";
    let fields = as_object(value, at)?;
    only(fields, &["schema", "request", "provider", "waiting"], at)?;
    echo(fields, request, at)?;
    if !matches!(request.operation, ForgeOperation::Waiting { .. }) {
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
        let ComponentDataValue::Array(cells) = item else {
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
        let parsed = reqwest::Url::parse(url).ok().filter(|parsed| {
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
            ComponentDataValue::Number(number)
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
    Ok(Answer::Waiting(WaitingList { reviews }))
}

impl ForgeState {
    /// The read of the waiting reviews, when one was started.
    pub(crate) fn waiting(&self) -> Option<&WaitingRead> {
        self.waiting.as_ref()
    }

    /// Lets go of a read, and of an answer that has not arrived: what it was
    /// for is no longer on screen.
    pub(crate) fn forget_waiting(&mut self) {
        self.waiting = None;
        self.waiting_job = None;
    }

    /// Starts reading the reviews waiting for the reviewer in `repository`
    /// (a web address with no credential in it) from `provider`. A read in
    /// progress, for this or another repository, is abandoned: only an answer
    /// to this one is accepted.
    ///
    /// A provider that did not declare `list` is never asked.
    pub(crate) fn request_waiting(&mut self, provider: &str, repository: &str) -> bool {
        let Some(declared) = self
            .provider(provider)
            .filter(|entry| entry.supports(ForgeCapability::List))
        else {
            return false;
        };
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.waiting = Some(WaitingRead {
            provider: provider.to_owned(),
            repository: repository.to_owned(),
            state: ForgeWaiting::Loading,
        });
        self.waiting_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider: provider.to_owned(),
                title,
                operation: ForgeOperation::Waiting {
                    repository: repository.to_owned(),
                },
            },
            Vec::new(),
        ));
        self.touch();
        true
    }

    /// Stores the reviews a provider listed, if they still answer the current
    /// read.
    pub(crate) fn store_waiting(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        list: WaitingList,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Waiting) {
            return false;
        }
        self.touch();
        if let Some(job) = self.waiting_job.as_mut() {
            job.answered = true;
        }
        if let Some(read) = self.waiting.as_mut() {
            read.state = ForgeWaiting::Loaded(list);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::AccountStore;

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn number(value: f64) -> ComponentDataValue {
        ComponentDataValue::Number(value)
    }

    fn array(values: Vec<ComponentDataValue>) -> ComponentDataValue {
        ComponentDataValue::Array(values)
    }

    fn object(fields: Vec<(&str, ComponentDataValue)>) -> ComponentDataValue {
        ComponentDataValue::Object(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

    fn request() -> ForgeRequest {
        ForgeRequest {
            generation: 5,
            plugin: "dev.proofread.github".to_owned(),
            provider: "github".to_owned(),
            title: "GitHub".to_owned(),
            operation: ForgeOperation::Waiting {
                repository: "https://github.com/octo/proofread".to_owned(),
            },
        }
    }

    fn row(index: u64) -> ComponentDataValue {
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

    fn answer(rows: Vec<ComponentDataValue>) -> ComponentDataValue {
        object(vec![
            ("schema", string(WAITING_SCHEMA)),
            ("request", number(5.)),
            ("provider", string("github")),
            ("waiting", array(rows)),
        ])
    }

    fn translated(value: &ComponentDataValue) -> Result<WaitingList, String> {
        match translate_waiting(value, &request())? {
            Answer::Waiting(list) => Ok(list),
            other => panic!("not a waiting list: {other:?}"),
        }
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
        let refused = |value: ComponentDataValue, needle: &str| {
            let error = translated(&value).expect_err("refused");
            assert!(error.contains(needle), "{needle}: {error}");
        };
        let with = |index: usize, value: ComponentDataValue| {
            let ComponentDataValue::Array(mut cells) = row(0) else {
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
        if let ComponentDataValue::Object(fields) = &mut extra {
            fields.push(("extra".to_owned(), number(1.)));
        }
        refused(extra, "extra");
        assert!(translated(&answer((0..MAX_WAITING as u64).map(row).collect())).is_ok());
    }

    #[test]
    fn a_list_answers_only_a_request_for_waiting_reviews() {
        let mut other = request();
        other.operation = ForgeOperation::Revisions {
            url: "https://github.com/octo/proofread/pull/12".to_owned(),
        };
        let error = translate_waiting(&answer(vec![row(0)]), &other).expect_err("refused");
        assert!(error.contains("waiting"), "{error}");
    }

    fn state_with(operations: Vec<ForgeCapability>) -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-waiting-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        state.configure(AccountStore::at(&directory), BTreeMap::new());
        state.begin_load("dev.proofread.github");
        let token = state
            .register_provider(
                "github",
                "GitHub",
                ProviderOptions {
                    operations: Some(operations),
                    hosts: vec!["github.com".to_owned()],
                    api_base: Some("https://api.github.com".to_owned()),
                    ..ProviderOptions::default()
                },
            )
            .expect("declared");
        state.finish_load("dev.proofread.github");
        (state, token)
    }

    const REPOSITORY: &str = "https://github.com/octo/proofread";

    #[test]
    fn the_operation_names_the_repository_and_nothing_else() {
        let (mut state, token) = state_with(vec![ForgeCapability::List]);
        assert!(state.request_waiting("github", REPOSITORY));
        let asked = state.side_requests("github", token);
        assert_eq!(asked.len(), 1);
        let (operation, responses) = state.request_payload(&asked[0]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&operation).unwrap(),
            serde_json::json!({"kind": "list", "repository": REPOSITORY})
        );
        assert_eq!(responses, "[]");
        assert_eq!(
            state.waiting().map(WaitingRead::state),
            Some(&ForgeWaiting::Loading)
        );
    }

    #[test]
    fn a_provider_that_does_not_declare_list_is_never_asked() {
        let (mut state, token) = state_with(vec![ForgeCapability::Open]);
        assert!(!state.request_waiting("github", REPOSITORY));
        assert!(state.waiting().is_none());
        assert!(state.side_requests("github", token).is_empty());
    }

    #[test]
    fn an_answer_to_an_abandoned_read_is_dropped() {
        let (mut state, token) = state_with(vec![ForgeCapability::List]);
        assert!(state.request_waiting("github", REPOSITORY));
        let first = state.side_requests("github", token)[0].generation();
        assert!(state.request_waiting("github", "https://github.com/octo/other"));
        let list = translated(&answer(vec![row(0)])).unwrap();
        assert!(
            !state.store_waiting(token, first, "github", list.clone()),
            "the read it answered was replaced"
        );
        assert_eq!(
            state.waiting().map(WaitingRead::state),
            Some(&ForgeWaiting::Loading)
        );
        let second = state.side_requests("github", token)[0].generation();
        assert!(state.store_waiting(token, second, "github", list.clone()));
        assert_eq!(
            state.waiting().map(WaitingRead::state),
            Some(&ForgeWaiting::Loaded(list))
        );
        state.forget_waiting();
        assert!(state.waiting().is_none());
    }

    #[test]
    fn opening_a_review_does_not_end_the_read() {
        let (mut state, token) = state_with(vec![ForgeCapability::List, ForgeCapability::Open]);
        assert!(state.request_waiting("github", REPOSITORY));
        let asked = state.side_requests("github", token)[0].generation();
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .expect("opens");
        let list = translated(&answer(vec![row(0)])).unwrap();
        assert!(
            state.store_waiting(token, asked, "github", list),
            "a read of the repository is not a read of the review"
        );
    }

    #[test]
    fn unloading_the_provider_forgets_its_read() {
        let (mut state, _) = state_with(vec![ForgeCapability::List]);
        assert!(state.request_waiting("github", REPOSITORY));
        state.unload("dev.proofread.github");
        assert!(state.waiting().is_none());
    }
}
