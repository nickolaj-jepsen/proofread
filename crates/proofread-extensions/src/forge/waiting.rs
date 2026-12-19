use super::discussion::{Job, Slot};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeWaiting {
    Loading,
    Loaded(WaitingList),
    Failed(ForgeFailure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingRead {
    pub(super) provider: String,
    pub(super) repository: String,
    pub(super) state: ForgeWaiting,
    /// What was listed when it was asked again without being asked to.
    before: Option<WaitingList>,
}

impl WaitingRead {
    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub fn state(&self) -> &ForgeWaiting {
        &self.state
    }

    /// The last list that still stands.
    pub fn list(&self) -> Option<&WaitingList> {
        match &self.state {
            ForgeWaiting::Loaded(list) => Some(list),
            ForgeWaiting::Failed(failure) if failure.kind().is_about_the_account() => None,
            ForgeWaiting::Loading | ForgeWaiting::Failed(_) => self.before.as_ref(),
        }
    }
}

impl ForgeState {
    pub(crate) fn waiting(&self) -> Option<&WaitingRead> {
        self.waiting.as_ref()
    }

    pub(crate) fn forget_waiting(&mut self) {
        self.waiting = None;
        self.waiting_job = None;
    }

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
            before: None,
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

    /// As [`Self::request_waiting`], while the list that was read stands until
    /// there is another.
    pub(crate) fn poll_waiting(&mut self, provider: &str, repository: &str) -> bool {
        let before = self
            .waiting
            .as_ref()
            .filter(|read| read.provider == provider && read.repository == repository)
            .and_then(WaitingRead::list)
            .cloned();
        let asked = self.request_waiting(provider, repository);
        if asked && let Some(read) = &mut self.waiting {
            read.before = before;
        }
        asked
    }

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
        self.learn_answered(Slot::Waiting);
        true
    }
}

#[cfg(test)]
mod tests {
    use proofread_forge_protocol::WAITING_SCHEMA;

    use super::*;
    use proofread_forge_transport::accounts::AccountStore;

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
        match translate_answer(value, &request(), &[])? {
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
        let error = translate_answer(&answer(vec![row(0)]), &other, &[]).expect_err("refused");
        assert!(error.contains("waiting"), "{error}");
    }

    fn state_with(operations: Vec<ForgeCapability>) -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-waiting-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        state.configure(
            AccountStore::in_data_home(Some(&directory)),
            BTreeMap::new(),
        );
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
    fn a_list_stands_while_it_is_polled_unless_the_account_is_refused() {
        let (mut state, token) = state_with(vec![ForgeCapability::List]);
        let list = translated(&answer(vec![row(0)])).unwrap();
        let listed = |state: &ForgeState| {
            let read = state.waiting().expect("a read");
            read.list().map(|list| list.reviews().len())
        };
        let generation = |state: &ForgeState| state.side_requests("github", token)[0].generation();
        let fail = |state: &mut ForgeState, kind| {
            let failure = ForgeFailure::new(kind, "No.");
            assert!(state.fail_side(generation(state), failure));
        };

        assert!(state.poll_waiting("github", REPOSITORY));
        assert_eq!(listed(&state), None, "nothing was read before");
        let first = generation(&state);
        assert!(state.store_waiting(token, first, "github", list.clone()));
        assert!(state.poll_waiting("github", REPOSITORY));
        assert_eq!(
            state.waiting().map(WaitingRead::state),
            Some(&ForgeWaiting::Loading)
        );
        assert_eq!(listed(&state), Some(1));
        fail(&mut state, ForgeFailureKind::Unreachable);
        assert_eq!(listed(&state), Some(1), "the network is away");
        assert!(state.poll_waiting("github", REPOSITORY));
        assert_eq!(listed(&state), Some(1));
        fail(&mut state, ForgeFailureKind::AccountRejected);
        assert_eq!(listed(&state), None);

        assert!(state.request_waiting("github", REPOSITORY));
        let next = generation(&state);
        assert!(state.store_waiting(token, next, "github", list));
        assert!(state.poll_waiting("github", "https://github.com/octo/other"));
        assert_eq!(listed(&state), None, "another repository");
        assert!(state.request_waiting("github", REPOSITORY));
        assert_eq!(listed(&state), None, "asked for by hand");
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
