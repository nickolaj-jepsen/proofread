use super::discussion::{Job, Slot};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeCommits {
    Unsupported,
    Loading,
    Loaded(CommitList),
    Failed(ForgeFailure),
}

impl ForgeState {
    pub(crate) fn commits(&self) -> Option<&ForgeCommits> {
        self.commits.as_ref()
    }

    pub(super) fn forget_commits(&mut self) {
        self.touch();
        self.commits = None;
        self.commits_job = None;
    }

    pub(crate) fn ensure_commits(&mut self) -> bool {
        if self.commits.is_some() {
            return false;
        }
        self.request_commits()
    }

    fn pinned_revisions(&self) -> Option<PinnedRevisions> {
        let review = self.reviews.as_ref()?.reviews().first()?;
        let id = |role: &str| {
            review
                .metadata()
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().id().to_owned())
        };
        PinnedRevisions::new(&id("Base")?, &id("Head")?)
    }

    pub(crate) fn request_commits(&mut self) -> bool {
        self.touch();
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let pinned = self.pinned_revisions();
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        if !declared.supports(ForgeCapability::Commits) {
            self.commits = Some(ForgeCommits::Unsupported);
            return false;
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.commits = Some(ForgeCommits::Loading);
        self.commits_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Commits { url, pinned },
            },
            Vec::new(),
        ));
        true
    }

    pub(crate) fn store_commits(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        list: CommitList,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Commits) {
            return false;
        }
        self.touch();
        if let Some(job) = self.commits_job.as_mut() {
            job.answered = true;
        }
        self.commits = Some(ForgeCommits::Loaded(list));
        self.learn_answered(Slot::Commits);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofread_forge_transport::accounts::AccountStore;
    use std::collections::BTreeMap;

    fn state_with(operations: Vec<ForgeCapability>) -> (ForgeState, u64) {
        let mut state = ForgeState::default();
        let directory = std::env::temp_dir().join(format!(
            "proofread-commits-state-{}-{:?}",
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
        state
            .request_open("https://github.com/octo/proofread/pull/12")
            .expect("opens");
        (state, token)
    }

    #[test]
    fn a_provider_that_does_not_declare_commits_is_never_asked_for_them() {
        let (mut state, token) = state_with(vec![ForgeCapability::Open]);
        assert!(
            state.commits().is_none(),
            "nothing is known before they are wanted"
        );
        assert!(!state.ensure_commits(), "nothing was started");
        assert_eq!(state.commits(), Some(&ForgeCommits::Unsupported));
        assert!(
            state.side_requests("github", token).is_empty(),
            "the provider has nothing to answer"
        );
        assert!(!state.request_commits());
        assert!(state.side_requests("github", token).is_empty());
    }
}
