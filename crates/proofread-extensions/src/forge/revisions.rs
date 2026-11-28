//! Noticing that an opened review moved, and reading its newer revision.
//!
//! Two more provider operations ride on the same contract as opening a review,
//! and the same rules hold: the provider cannot reach the network and never sees
//! an account token, and neither operation writes anything.
//!
//! - **`revisions`** asks only where the review is now: the provider answers
//!   with fetches (a single GET of the review itself) and then with
//!   `proofread.forge-revisions/1`: `{schema, request, provider, base: {name,
//!   id}, head: {name, id}}`. It touches nothing on screen.
//! - **an update** is the ordinary `open` operation at the revisions the
//!   reviewer chose to move to. Its answer is *staged*, not displayed: the review
//!   on screen stays what it was until the workspace applies the staged one in a
//!   single step, so a read that fails leaves the old review untouched.

use proofread_review::ReviewSet;

use super::discussion::{Job, Slot};
use super::*;

/// The schema of a provider's answer with where a review is now.
pub(crate) const REVISIONS_SCHEMA: &str = "proofread.forge-revisions/1";

/// Where a review's base and head are now, by the names and ids the provider
/// gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeRevisions {
    pub(super) base: (String, String),
    pub(super) head: (String, String),
}

impl ForgeRevisions {
    /// The base's name and full id.
    pub fn base(&self) -> (&str, &str) {
        (&self.base.0, &self.base.1)
    }

    /// The head's name and full id.
    pub fn head(&self) -> (&str, &str) {
        (&self.head.0, &self.head.1)
    }
}

/// What the last look for a newer revision found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevisionCheck {
    /// The provider does not say where a review is now.
    Unsupported,
    /// The look is under way.
    Checking,
    /// Where the review is now.
    Latest(ForgeRevisions),
    /// The look failed, and why.
    Failed(ForgeFailure),
}

/// Where an update stands. It is read beside the review on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeUpdate {
    /// The newer review is being read.
    Reading,
    /// The newer review is read and waits to be applied.
    Ready,
    /// The newer review could not be read, and why.
    Failed(ForgeFailure),
}

/// A newer review that has been read and is waiting to replace the one shown.
#[derive(Clone, Debug)]
pub(crate) struct Staged {
    pub(crate) reviews: ReviewSet,
    pub(crate) pinned: PinnedRevisions,
    pub(crate) url: String,
    pub(crate) provider: String,
}

pub(crate) fn translate_revisions(
    value: &ComponentDataValue,
    request: &ForgeRequest,
) -> Result<Answer, String> {
    let at = "the revisions";
    let fields = as_object(value, at)?;
    only(
        fields,
        &["schema", "request", "provider", "base", "head"],
        at,
    )?;
    echo(fields, request, at)?;
    let side = |name: &str| -> Result<(String, String), String> {
        let at = format!("the revisions' {name}");
        let fields = as_object(field(fields, name, &at)?, &at)?;
        only(fields, &["name", "id"], &at)?;
        let name_text = text(field(fields, "name", &at)?, "name", &at, MAX_REVISION_NAME)?;
        let id = identity(field(fields, "id", &at)?, "id", &at, MAX_REVISION_ID)?;
        Ok((name_text, id))
    };
    Ok(Answer::Revisions(ForgeRevisions {
        base: side("base")?,
        head: side("head")?,
    }))
}

impl ForgeState {
    /// The last look for a newer revision of the opened review.
    pub(crate) fn revision_check(&self) -> Option<&RevisionCheck> {
        self.revision_check.as_ref()
    }

    /// Where the update of the opened review stands.
    pub(crate) fn update_state(&self) -> Option<&ForgeUpdate> {
        self.update_state.as_ref()
    }

    /// The newer review that was read and waits to be applied.
    pub(crate) fn staged_reviews(&self) -> Option<&ReviewSet> {
        self.staged.as_ref().map(|staged| &staged.reviews)
    }

    /// Forget a look and an update that belonged to the review that was open.
    pub(super) fn forget_revisions(&mut self) {
        self.revision_check = None;
        self.revisions_job = None;
        self.update_state = None;
        self.update_job = None;
        self.staged = None;
    }

    /// Starts looking where the opened review is now.
    ///
    /// Returns whether a look was started: a provider that does not declare the
    /// operation is "unsupported", and nothing is asked of it.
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
            // One look at a time: the one under way answers for both asks.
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

    /// Starts reading the opened review again at `pinned`, to replace the
    /// review on screen once it has been read.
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

    /// Lets go of an update that was asked for.
    pub(crate) fn cancel_update(&mut self) {
        self.update_state = None;
        self.update_job = None;
        self.staged = None;
        self.touch();
    }

    /// Replaces the review on screen with the staged one, in one step, and
    /// reads its discussion again. Returns whether there was one.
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
        // leaves: it belongs to nothing now.
        self.forget_submission();
        self.reviews = Some(staged.reviews);
        self.failure = None;
        self.update_state = None;
        self.update_job = None;
        self.revision_check = None;
        self.revisions_job = None;
        self.touch();
        // The commits the reviewer was reading follow the new pins; a list not
        // asked for yet is still not read.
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
        self.touch();
        true
    }
}
