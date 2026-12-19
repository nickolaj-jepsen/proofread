use proofread_review::ReviewSet;

use super::discussion::{Job, Slot};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevisionCheck {
    Unsupported,
    Checking,
    Latest(ForgeRevisions),
    Failed(ForgeFailure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeUpdate {
    Reading,
    Ready,
    Failed(ForgeFailure),
}

#[derive(Clone, Debug)]
pub(crate) struct Staged {
    pub(crate) reviews: ReviewSet,
    pub(crate) pinned: PinnedRevisions,
    pub(crate) url: String,
    pub(crate) provider: String,
}

impl ForgeState {
    pub(crate) fn revision_check(&self) -> Option<&RevisionCheck> {
        self.revision_check.as_ref()
    }

    pub(crate) fn update_state(&self) -> Option<&ForgeUpdate> {
        self.update_state.as_ref()
    }

    pub(crate) fn staged_reviews(&self) -> Option<&ReviewSet> {
        self.staged.as_ref().map(|staged| &staged.reviews)
    }

    pub(super) fn forget_revisions(&mut self) {
        self.revision_check = None;
        self.revisions_job = None;
        self.update_state = None;
        self.update_job = None;
        self.staged = None;
    }

    pub(crate) fn request_revision_check(&mut self) -> bool {
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        if !declared.supports(ForgeCapability::Revisions) {
            self.revision_check = Some(RevisionCheck::Unsupported);
            return false;
        }
        if self.revisions_job.as_ref().is_some_and(|job| !job.answered) {
            return false;
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.revision_check = Some(RevisionCheck::Checking);
        self.revisions_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Revisions { url },
            },
            Vec::new(),
        ));
        self.touch();
        true
    }

    pub(crate) fn request_update(&mut self, pinned: PinnedRevisions) -> bool {
        let Some((provider, url)) = self.opened_url() else {
            return false;
        };
        let Some(declared) = self.provider(&provider) else {
            return false;
        };
        if !declared.supports(ForgeCapability::Open) {
            return false;
        }
        let (plugin, title) = (declared.plugin.clone(), declared.title.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        self.staged = None;
        self.update_state = Some(ForgeUpdate::Reading);
        self.update_job = Some(Job::new(
            ForgeRequest {
                generation: self.generation,
                plugin,
                provider,
                title,
                operation: ForgeOperation::Open {
                    url,
                    pinned: Some(pinned),
                },
            },
            Vec::new(),
        ));
        self.touch();
        true
    }

    pub(crate) fn cancel_update(&mut self) {
        self.update_state = None;
        self.update_job = None;
        self.staged = None;
        self.touch();
    }

    pub(crate) fn apply_update(&mut self) -> bool {
        let Some(staged) = self.staged.take() else {
            return false;
        };
        let operation = ForgeOperation::Open {
            url: staged.url.clone(),
            pinned: Some(staged.pinned.clone()),
        };
        if let Some(request) = self.request.as_mut() {
            request.operation = operation.clone();
        }
        self.last_open = Some((staged.provider, operation));
        // What was being prepared was pinned to the revisions this update
        // leaves, so it is let go. A review already posted is not: it has its
        // own request and answer, and this update does not recall it.
        self.cancel_submission();
        self.reviews = Some(Arc::new(staged.reviews));
        self.failure = None;
        self.update_state = None;
        self.update_job = None;
        self.revision_check = None;
        self.revisions_job = None;
        self.touch();
        let reading_commits = self.commits.is_some();
        self.forget_commits();
        if reading_commits {
            self.request_commits();
        }
        self.begin_threads_after_open();
        true
    }

    pub(crate) fn store_revisions(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        latest: ForgeRevisions,
    ) -> bool {
        match self.live(token, generation, provider) {
            Some(Slot::Revisions) => {}
            Some(Slot::Submit) => {
                // A submission reads where the review is now for itself: its
                // answer is for the submission, not for the notice about a
                // newer revision.
                self.learn_answered(Slot::Submit);
                self.submit_checked(latest);
                return true;
            }
            _ => return false,
        }
        self.touch();
        if let Some(job) = self.revisions_job.as_mut() {
            job.answered = true;
        }
        self.revision_check = Some(RevisionCheck::Latest(latest));
        self.learn_answered(Slot::Revisions);
        true
    }

    pub(crate) fn store_staged(
        &mut self,
        token: u64,
        generation: u64,
        provider: &str,
        reviews: ReviewSet,
    ) -> bool {
        if self.live(token, generation, provider) != Some(Slot::Update) {
            return false;
        }
        let Some(job) = self.update_job.as_mut() else {
            return false;
        };
        let ForgeOperation::Open {
            url,
            pinned: Some(pinned),
        } = job.request.operation.clone()
        else {
            return false;
        };
        job.answered = true;
        self.staged = Some(Staged {
            reviews,
            pinned,
            url,
            provider: provider.to_owned(),
        });
        self.update_state = Some(ForgeUpdate::Ready);
        self.learn_answered(Slot::Update);
        self.touch();
        true
    }
}
