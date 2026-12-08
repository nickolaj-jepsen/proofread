//! The pull requests waiting for the reviewer's review in one repository: the
//! host's side of `list` asked for a `repository`.
//!
//! The answer, `proofread.forge-waiting/1`, is read by
//! `proofread_forge_protocol::translate_waiting`, which documents its wire
//! shape and limits. Here the host converts the runtime's answer to plain data,
//! names the request it must answer, and keeps the read's state.

use proofread_forge_protocol::{Operation, Request};

use super::discussion::{Job, Slot};
use super::*;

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

/// Reads a provider's answer with the reviews waiting for the reviewer.
pub(crate) fn translate_waiting(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<Answer, String> {
    let expected = Request {
        generation: request.generation,
        provider: &request.provider,
        operation: match request.operation {
            ForgeOperation::Waiting { .. } => Operation::Waiting,
            _ => Operation::Other,
        },
    };
    proofread_forge_protocol::translate_waiting(&super::plain::plain(value)?, &expected)
        .map(Answer::Waiting)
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
    use proofread_forge_protocol::WAITING_SCHEMA;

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
