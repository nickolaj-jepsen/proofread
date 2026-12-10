//! The open pull request of one branch: the host's side of `pull`.
//!
//! The answer, `proofread.forge-branch-pull/1`, is read by
//! `proofread_forge_protocol::translate_branch_pull`, which documents its wire
//! shape. Here the host keeps the look's state, as it does for the waiting
//! list. The branch name is untrusted: it is carried to the provider as a value
//! and never becomes part of a path here.

use super::discussion::{Job, Slot};
use super::*;

/// Where the look for one branch's pull request stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeBranchPull {
    /// The provider is being asked.
    Loading,
    /// What the provider found: the pull request, or none.
    Loaded(BranchPull),
    /// It could not be found out, and why.
    Failed(ForgeFailure),
}

/// The look for a branch's pull request, and what it was for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPullRead {
    pub(super) provider: String,
    pub(super) repository: String,
    pub(super) branch: String,
    pub(super) state: ForgeBranchPull,
}

impl BranchPullRead {
    /// The provider that was asked.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// The repository it was asked about, as it was sent.
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// The branch it was asked about, as it was sent.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// Where the look stands.
    pub fn state(&self) -> &ForgeBranchPull {
        &self.state
    }
}

impl ForgeState {
    /// The look for a branch's pull request, when one was started.
    pub(crate) fn branch_pull(&self) -> Option<&BranchPullRead> {
        self.branch_pull.as_ref()
    }

    /// Lets go of a look, and of an answer that has not arrived.
    pub(crate) fn forget_branch_pull(&mut self) {
        self.branch_pull = None;
        self.branch_pull_job = None;
    }

    /// Starts looking for the open pull request whose head is `branch` of
    /// `repository` (a web address with no credential in it) with `provider`.
    /// A look in progress, for this or another branch, is abandoned: only an
    /// answer to this one is accepted.
    ///
    /// A provider that did not declare `pull` is never asked.
    pub(crate) fn request_branch_pull(
        &mut self,
        provider: &str,
        repository: &str,
        branch: &str,
    ) -> bool {
        let Some(declared) = self
            .provider(provider)
            .filter(|entry| entry.supports(ForgeCapability::Pull))
        else {
            return false;
        };
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.branch_pull = Some(BranchPullRead {
            provider: provider.to_owned(),
            repository: repository.to_owned(),
            branch: branch.to_owned(),
            state: ForgeBranchPull::Loading,
        });
        self.branch_pull_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider: provider.to_owned(),
                title,
                operation: ForgeOperation::Pull {
                    repository: repository.to_owned(),
                    branch: branch.to_owned(),
                },
            },
            Vec::new(),
        ));
        self.touch();
        true
    }

    /// Stores what a provider found, if it still answers the current look.
    pub(crate) fn store_branch_pull(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        found: BranchPull,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::BranchPull) {
            return false;
        }
        self.touch();
        if let Some(job) = self.branch_pull_job.as_mut() {
            job.answered = true;
        }
        if let Some(read) = self.branch_pull.as_mut() {
            read.state = ForgeBranchPull::Loaded(found);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use proofread_forge_protocol::BRANCH_PULL_SCHEMA;

    use super::*;
    use proofread_forge_transport::accounts::AccountStore;

    fn string(value: &str) -> ComponentDataValue {
        ComponentDataValue::String(value.to_owned())
    }

    fn row() -> ComponentDataValue {
        ComponentDataValue::Array(vec![
            string("https://github.com/octo/proofread/pull/12"),
            ComponentDataValue::Number(12.),
            string("Add the reader"),
            string("ada"),
        ])
    }

    fn answer(generation: f64, pull: ComponentDataValue) -> ComponentDataValue {
        ComponentDataValue::Object(vec![
            ("schema".to_owned(), string(BRANCH_PULL_SCHEMA)),
            ("request".to_owned(), ComponentDataValue::Number(generation)),
            ("provider".to_owned(), string("github")),
            ("pull".to_owned(), pull),
        ])
    }

    fn request(operation: ForgeOperation) -> ForgeRequest {
        ForgeRequest {
            generation: 5,
            plugin: "dev.proofread.github".to_owned(),
            provider: "github".to_owned(),
            title: "GitHub".to_owned(),
            operation,
        }
    }

    fn pull_request() -> ForgeRequest {
        request(ForgeOperation::Pull {
            repository: REPOSITORY.to_owned(),
            branch: "topic".to_owned(),
        })
    }

    fn translated(value: &ComponentDataValue) -> Result<BranchPull, String> {
        match translate_answer(value, &pull_request(), &[])? {
            Answer::BranchPull(found) => Ok(found),
            other => panic!("not a branch's pull request: {other:?}"),
        }
    }

    const REPOSITORY: &str = "https://github.com/octo/proofread";

    fn state_with(operations: Vec<ForgeCapability>) -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-branch-pull-state-{}-{:?}",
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

    #[test]
    fn the_answer_is_read_and_a_breach_of_the_contract_is_refused() {
        let found = translated(&answer(5., row())).expect("read");
        assert_eq!(found.pull().map(WaitingReview::number), Some(12));
        assert_eq!(
            translated(&answer(5., ComponentDataValue::Null))
                .unwrap()
                .pull(),
            None
        );
        assert!(
            translated(&answer(6., row())).is_err(),
            "another generation"
        );
        let mut other = request(ForgeOperation::Waiting {
            repository: REPOSITORY.to_owned(),
        });
        other.generation = 5;
        let error = translate_answer(&answer(5., row()), &other, &[]).expect_err("refused");
        assert!(error.contains("branch"), "{error}");
    }

    #[test]
    fn the_operation_carries_the_repository_and_the_branch_as_values() {
        let (mut state, token) = state_with(vec![ForgeCapability::Pull]);
        let branch = "x/../../user?#@evil";
        assert!(state.request_branch_pull("github", REPOSITORY, branch));
        let asked = state.side_requests("github", token);
        assert_eq!(asked.len(), 1);
        let (operation, responses) = state.request_payload(&asked[0]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&operation).unwrap(),
            serde_json::json!({"kind": "pull", "repository": REPOSITORY, "branch": branch})
        );
        assert_eq!(responses, "[]");
        assert_eq!(
            state.branch_pull().map(BranchPullRead::state),
            Some(&ForgeBranchPull::Loading)
        );
    }

    #[test]
    fn a_provider_that_does_not_declare_pull_is_never_asked() {
        let (mut state, token) = state_with(vec![ForgeCapability::List, ForgeCapability::Open]);
        assert!(!state.request_branch_pull("github", REPOSITORY, "topic"));
        assert!(state.branch_pull().is_none());
        assert!(state.side_requests("github", token).is_empty());
    }

    #[test]
    fn an_answer_to_an_abandoned_look_is_dropped() {
        let (mut state, token) = state_with(vec![ForgeCapability::Pull]);
        assert!(state.request_branch_pull("github", REPOSITORY, "topic"));
        let first = state.side_requests("github", token)[0].generation();
        assert!(state.request_branch_pull("github", REPOSITORY, "other"));
        let found = translated(&answer(5., row())).unwrap();
        assert!(
            !state.store_branch_pull(token, first, "github", found.clone()),
            "the look it answered was replaced"
        );
        assert_eq!(
            state.branch_pull().map(BranchPullRead::state),
            Some(&ForgeBranchPull::Loading)
        );
        let second = state.side_requests("github", token)[0].generation();
        assert!(state.store_branch_pull(token, second, "github", found.clone()));
        assert_eq!(
            state.branch_pull().map(BranchPullRead::state),
            Some(&ForgeBranchPull::Loaded(found))
        );
        state.forget_branch_pull();
        assert!(state.branch_pull().is_none());
    }

    #[test]
    fn unloading_the_provider_forgets_its_look() {
        let (mut state, _) = state_with(vec![ForgeCapability::Pull]);
        assert!(state.request_branch_pull("github", REPOSITORY, "topic"));
        state.unload("dev.proofread.github");
        assert!(state.branch_pull().is_none());
    }
}
