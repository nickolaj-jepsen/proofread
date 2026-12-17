//! Coming back to the review that was being read.
//!
//! The workspace state records the one review the reviewer had open: which
//! comparison, at which pinned revisions, in which mode, and the file and change
//! they were on. On the next start that review is opened again at exactly those
//! revisions — a branch or a pull request that moved on while the application
//! was closed does not move the review — and the draft of its findings is
//! followed from the same record.
//!
//! The review is opened by the same commands a reviewer uses (opening the
//! checkout, comparing two pinned revisions, opening a pull request by its
//! address), so nothing about it is trusted from the record: a repository that
//! is gone, a revision that no longer exists, or a pull request that cannot be
//! fetched is stated with what was being reviewed and why it cannot be shown,
//! and the draft stays reachable. Resuming never reads a verdict into the
//! draft and never changes or deletes it.

use proofread_comparison::short_revision;

use proofread_extensions::ForgeFailureKind;
use proofread_review::{ReviewId, ReviewKey, ReviewSourceId};
use proofread_review_id::branch_draft_key;

use super::*;
use crate::revisions::Applied;
use crate::scope::ReviewScope;
use proofread_review_index::KnownReview;
use proofread_ui_reader::detail::DetailPosition;
use proofread_workspace_store::{
    SavedBranch, SavedPlace, SavedPullRequest, SavedReview, SavedRevision, SavedSubject,
    SavedUpdate,
};

/// A review being brought back, and where that stands.
pub(super) struct Resume {
    review: SavedReview,
    /// The checkout a local review is read in, on this machine or another host.
    worktree: Option<RepositoryLocation>,
    phase: Phase,
}

enum Phase {
    /// Waiting for what the review needs: the repository, or the provider.
    Waiting,
    /// The review has been asked for and has not answered yet.
    Reading,
    /// The review cannot be shown, and why.
    Failed {
        reason: String,
        /// The account the failure asks the reviewer to connect, when it does.
        account: Option<String>,
    },
}

impl Resume {
    pub(super) fn is_waiting(&self) -> bool {
        matches!(self.phase, Phase::Waiting)
    }
}

impl Proofread {
    /// Begin bringing back the review a previous run was reading.
    ///
    /// The record is kept as the workspace's own current review until the
    /// review is shown again, so a start that has not got there yet never
    /// writes over it. The destination is projected once: entering a source
    /// that opens synchronously does it, and every other case (waiting, local,
    /// failed or a checkout on another host) is handed to the reader here.
    pub(super) fn begin_resume(
        &mut self,
        review: SavedReview,
        worktree: Option<RepositoryLocation>,
        cx: &mut Context<Self>,
    ) {
        if let SavedSubject::Branch(branch) = review.subject() {
            // The checkout and the review's repository must be on the same
            // host, or a draft of one would be read and written under the
            // other.
            let agrees = worktree.as_ref().is_some_and(|location| {
                RepositoryLocation::saved(
                    &branch.repository,
                    proofread_git::RepositoryId::host_named(&branch.repository),
                    location.path(),
                )
                .as_ref()
                    == Some(location)
            });
            if !agrees {
                self.project_destination(cx);
                return;
            }
        }
        self.keep_forge_through_restore =
            matches!(review.subject(), SavedSubject::PullRequest(_)) && worktree.is_some();
        self.review.committed_review = Some(review.clone());
        // The tab that was open comes back with the review, whether a restart
        // or a switch reopens it.
        self.review.column.tab = ColumnTab::from_token(review.tab());
        self.review.resume = Some(Resume {
            review,
            worktree,
            phase: Phase::Waiting,
        });
        if !self.advance_forge_resume(cx) {
            // The review being brought back is what the first frame reads: its
            // draft is handed to the reader here, before any read answers.
            self.project_destination(cx);
        }
    }

    /// The draft the resumed review keeps, before the review itself is shown.
    pub(super) fn resume_scope(&self) -> Option<ReviewScope> {
        let resume = self.review.resume.as_ref()?;
        Some(match resume.review.subject() {
            SavedSubject::Branch(branch) => {
                let key = branch_draft_key(
                    &branch.repository,
                    branch.target.name(),
                    branch.feature.name(),
                );
                ReviewScope {
                    key,
                    base_revision: branch.target.id().to_owned(),
                    head_revision: branch.feature.id().to_owned(),
                }
            }
            SavedSubject::PullRequest(pull) => ReviewScope {
                key: ReviewKey::new(
                    ReviewSourceId::new(pull.draft_source.clone()),
                    ReviewId::new(pull.draft_review.clone()),
                ),
                base_revision: pull.base.clone(),
                head_revision: pull.head.clone(),
            },
        })
    }

    /// Whether a resumed review is not yet on screen, so a finding cannot be
    /// written against a comparison.
    pub(super) fn is_resuming(&self) -> bool {
        self.review.resume.is_some()
    }

    /// Whether the review being brought back is a pull request's.
    pub(super) fn is_resuming_pull_request(&self) -> bool {
        self.review
            .resume
            .as_ref()
            .is_some_and(|resume| matches!(resume.review.subject(), SavedSubject::PullRequest(_)))
    }

    /// What the commits of the branch review on screen are, for the line that
    /// says more than its name: read from the comparison once it is ready, and
    /// until then what was last recorded. Only a review started from a commit
    /// has any.
    fn current_facts(
        &self,
        branch: &crate::branch::BranchReview,
        request: &BranchRequest,
        cx: &App,
    ) -> Option<proofread_comparison::ReviewFacts> {
        request.shape()?;
        if let Some(ready) = branch.own_comparison() {
            return Some(crate::review_name::facts_of(
                ready.commits(),
                ready.commits_truncated(),
            ));
        }
        // Until the comparison is read, what was last recorded stands for this
        // review only: another review's facts would describe a repository or a
        // pinned subject that is not the one on screen.
        let kept = match self.review.committed_review.as_ref()?.subject() {
            SavedSubject::Branch(kept) => kept,
            SavedSubject::PullRequest(_) => return None,
        };
        let repository = self.local.read(cx).summary()?.id().as_str().to_owned();
        committed_facts(kept, &repository, request)
    }

    /// The review on screen as the state file records it.
    ///
    /// While a resumed review has not been shown, the record it was resumed
    /// from stands: opening the application must not forget the review it is
    /// still bringing back.
    pub(super) fn current_saved_review(&self, cx: &App) -> Option<SavedReview> {
        if let Some(resume) = &self.review.resume {
            return Some(resume.review.clone());
        }
        if let Some(branch) = &self.review.branch {
            let request = branch.request();
            let repository = self.local.read(cx).summary()?.id().as_str().to_owned();
            let place = self.current_place(&branch.shown_request().comparison_id(), cx);
            let revision = |pin: &PinnedRevision| SavedRevision::new(pin.name(), pin.id());
            return SavedReview::new(
                SavedSubject::Branch(SavedBranch {
                    repository,
                    target: revision(request.base()),
                    feature: revision(request.head()),
                    mode: request.mode(),
                    on: request.on().map(str::to_owned),
                    shape: request.shape().cloned(),
                    facts: self.current_facts(branch, request, cx),
                }),
                place,
            )
            .map(|review| {
                review
                    .with_update(self.saved_update())
                    .with_tab(Some(self.review.column.tab.token()))
                    .with_since(branch.since().cloned())
            });
        }
        if matches!(self.active, Some(ActiveSource::Forge { .. })) {
            let host = self.extensions.read(cx);
            if !host.forge_is_opening() {
                return None;
            }
            let (provider, address) = host.forge_opened_address()?;
            let scope = self.shown_scope(cx)?;
            let reviews = host.forge_reviews()?;
            let title = reviews
                .reviews()
                .first()
                .map(|review| review.metadata().title().to_owned())
                .unwrap_or_default();
            let place = self
                .selected
                .as_ref()
                .map(|selected| self.current_place(selected, cx))
                .unwrap_or_default();
            return SavedReview::new(
                SavedSubject::PullRequest(SavedPullRequest {
                    provider,
                    address,
                    title,
                    base: scope.base_revision,
                    head: scope.head_revision,
                    draft_source: scope.key.source().as_str().to_owned(),
                    draft_review: scope.key.review().as_str().to_owned(),
                }),
                place,
            )
            .map(|review| {
                review
                    .with_update(self.saved_update())
                    .with_tab(Some(self.review.column.tab.token()))
            });
        }
        None
    }

    /// What the last update did, as the state file keeps it.
    fn saved_update(&self) -> Option<SavedUpdate> {
        let applied = self.review.revisions.applied.as_ref()?;
        Some(SavedUpdate {
            from: applied.from.clone(),
            changed: applied.changed.iter().cloned().collect(),
            left: applied.left,
            covered_left: applied.covered_left,
            notes: applied.notes.clone(),
        })
    }

    /// Bring back the markers and notes the last update of a resumed review
    /// left, so the review reads as it did when it was closed.
    pub(super) fn restore_update_record(&mut self, review: &SavedReview, cx: &mut Context<Self>) {
        let Some(update) = review.update() else {
            return;
        };
        let (roles, to) = match review.subject() {
            SavedSubject::Branch(branch) => (
                if proofread_git::is_uncommitted_name(branch.feature.name()) {
                    crate::revisions::UNCOMMITTED_ROLES
                } else {
                    ("target", "feature")
                },
                (
                    branch.target.id().to_owned(),
                    branch.feature.id().to_owned(),
                ),
            ),
            SavedSubject::PullRequest(pull) => {
                (("base", "head"), (pull.base.clone(), pull.head.clone()))
            }
        };
        let changed: std::collections::BTreeSet<String> = update.changed.iter().cloned().collect();
        self.review.revisions.applied = Some(Applied {
            roles,
            from: update.from.clone(),
            to,
            changed: changed.clone(),
            left: update.left,
            covered_left: update.covered_left,
            notes: update.notes.clone(),
        });
        self.detail
            .update(cx, |detail, cx| detail.set_updated_paths(changed, cx));
    }

    /// Where the detail region is in `comparison`, when it shows it.
    fn current_place(&self, comparison: &ComparisonId, cx: &App) -> SavedPlace {
        let detail = self.detail.read(cx);
        if !detail.shows_comparison(comparison) {
            return SavedPlace::default();
        }
        detail
            .position()
            .map(|position| SavedPlace {
                file: position.file().map(|file| file.as_str().to_owned()),
                path: position.path().map(str::to_owned),
                change: position.change(),
            })
            .unwrap_or_default()
    }

    /// Write the review on screen when it is not what the file already says.
    ///
    /// Called wherever the review, its mode, the file or the change may have
    /// moved; the state is written on every such change, not on a clean close,
    /// so a session that is killed comes back to where it was.
    pub(super) fn note_review(&mut self, cx: &mut Context<Self>) {
        let current = self.current_saved_review(cx);
        self.follow_review_with_sidebar(current.is_some(), cx);
        if current == self.review.committed_review {
            return;
        }
        self.review.committed_review = current;
        self.persist_workspace(cx);
        self.keep_review_record(cx);
    }

    /// Collapse the sidebar when a review opens and show it again when the
    /// window returns to the repository. Only the change of view does this:
    /// within a view the sidebar is the reviewer's, and Ctrl+B is how.
    fn follow_review_with_sidebar(&mut self, reviewing: bool, cx: &mut Context<Self>) {
        if self.sidebar.review_open == reviewing {
            return;
        }
        self.sidebar.review_open = reviewing;
        if self.sidebar.collapsed != reviewing {
            self.sidebar.collapsed = reviewing;
            self.persist_workspace(cx);
        }
        cx.notify();
    }

    /// Make the destination of the next presentation the saved place.
    fn land_on_saved_place(&mut self, place: &SavedPlace, cx: &mut Context<Self>) {
        let position = DetailPosition::restored(
            place.file.clone().map(FileId::new),
            place.path.clone(),
            place.change,
        );
        self.detail
            .update(cx, |detail, _| detail.land_next_on(position));
    }

    /// Open a resumed local review once its repository is open.
    pub(super) fn advance_resume_for_repository(&mut self, cx: &mut Context<Self>) {
        let Some(resume) = self
            .review
            .resume
            .as_ref()
            .filter(|resume| resume.is_waiting())
        else {
            return;
        };
        let SavedSubject::Branch(branch) = resume.review.subject().clone() else {
            return;
        };
        let place = resume.review.place().clone();
        let since = resume.review.since().cloned();
        enum Repository {
            Waiting,
            Gone(String),
            Open(String),
        }
        let state = {
            let local = self.local.read(cx);
            match local.state() {
                LocalRepositoryState::Closed | LocalRepositoryState::Opening { .. } => {
                    Repository::Waiting
                }
                LocalRepositoryState::Failed { path, problem } => Repository::Gone(format!(
                    "{} could not be opened as a Git repository: {problem}",
                    path.display()
                )),
                LocalRepositoryState::Open { summary, .. } => {
                    Repository::Open(summary.id().as_str().to_owned())
                }
            }
        };
        match state {
            Repository::Waiting => {}
            Repository::Gone(reason) => self.fail_resume(reason, None, cx),
            Repository::Open(identity) if identity != branch.repository => self.fail_resume(
                "The checkout now holds a different repository than the one this review was read in."
                    .to_owned(),
                None,
                cx,
            ),
            Repository::Open(_) => {
                let pin = |revision: &SavedRevision| PinnedRevision::new(revision.name(), revision.id());
                let request = BranchRequest::new(pin(&branch.target), pin(&branch.feature), branch.mode)
                    .with_on(branch.on.clone())
                    .with_shape(branch.shape.clone());
                if let Some(resume) = self.review.resume.as_mut() {
                    resume.phase = Phase::Reading;
                }
                self.land_on_saved_place(&place, cx);
                self.show_branch_since(request, since, cx);
            }
        }
    }

    /// The resumed branch comparison is on screen: the review is back.
    pub(super) fn finish_branch_resume(&mut self, request: &BranchRequest, cx: &mut Context<Self>) {
        let Some(resume) = &self.review.resume else {
            return;
        };
        let SavedSubject::Branch(branch) = resume.review.subject() else {
            return;
        };
        let same = branch.target.id() == request.base().id()
            && branch.feature.id() == request.head().id()
            && branch.mode == request.mode();
        if same {
            let review = resume.review.clone();
            self.review.resume = None;
            self.reviews.reopened(&KnownReview::key_of(&review));
            self.restore_update_record(&review, cx);
            // The branch may have moved while the application was closed.
            self.check_for_revisions(false, cx);
        }
    }

    /// The resumed branch comparison could not be read.
    pub(super) fn fail_branch_resume(
        &mut self,
        request: &BranchRequest,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(resume) = &self.review.resume else {
            return;
        };
        let SavedSubject::Branch(branch) = resume.review.subject() else {
            return;
        };
        if branch.target.id() == request.base().id()
            && branch.feature.id() == request.head().id()
            && matches!(resume.phase, Phase::Reading)
        {
            self.fail_resume(message.to_owned(), None, cx);
        }
    }

    /// Open a resumed pull request as soon as its provider is declared, and
    /// follow what the host says about it.
    ///
    /// Returns whether it entered the pull request's source, which already
    /// projected the destination; callers that need a projection must make
    /// one when it did not.
    pub(super) fn advance_forge_resume(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(resume) = self.review.resume.as_ref() else {
            return false;
        };
        let SavedSubject::PullRequest(pull) = resume.review.subject().clone() else {
            return false;
        };
        match &resume.phase {
            Phase::Waiting => {
                let declared = self
                    .extensions
                    .read(cx)
                    .forge_providers()
                    .iter()
                    .any(|entry| entry.id() == pull.provider);
                if !declared {
                    return false;
                }
                let opened = self.extensions.update(cx, |host, cx| {
                    host.open_forge_review_at(&pull.address, &pull.base, &pull.head, cx)
                });
                match opened {
                    Ok(provider) => {
                        if let Some(resume) = self.review.resume.as_mut() {
                            resume.phase = Phase::Reading;
                        }
                        self.enter_source(ActiveSource::Forge { provider }, None, cx);
                        true
                    }
                    Err(problem) => {
                        self.fail_resume(problem, None, cx);
                        false
                    }
                }
            }
            Phase::Reading | Phase::Failed { .. } => {
                let failure = self.extensions.read(cx).forge_failure();
                match failure {
                    Some(failure) => {
                        let (reason, account) = forge_reason(&pull.provider, &failure);
                        let changed = !matches!(
                            &self.review.resume.as_ref().map(|resume| &resume.phase),
                            Some(Phase::Failed { reason: held, .. }) if *held == reason
                        );
                        if changed {
                            self.fail_resume(reason, account, cx);
                        }
                    }
                    None => {
                        if let Some(resume) = self.review.resume.as_mut()
                            && matches!(resume.phase, Phase::Failed { .. })
                        {
                            resume.phase = Phase::Reading;
                        }
                    }
                }
                false
            }
        }
    }

    /// Whether the pull request that arrived is the revisions that were read.
    ///
    /// A provider that ignores the pinned revisions and answers with the pull
    /// request as it is now must not replace what the reviewer was reading, so
    /// the answer is refused with the reason. Returns whether to show it.
    pub(super) fn accept_resumed_review(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(resume) = &self.review.resume else {
            return true;
        };
        let SavedSubject::PullRequest(pull) = resume.review.subject().clone() else {
            return true;
        };
        let Some(scope) = self.shown_scope(cx) else {
            return true;
        };
        if scope.base_revision == pull.base && scope.head_revision == pull.head {
            let place = resume.review.place().clone();
            self.land_on_saved_place(&place, cx);
            return true;
        }
        self.fail_resume(
            format!(
                "The provider answered with revisions {} → {} instead of the ones you were \
                 reading, {} → {}. They are not shown in their place.",
                short_revision(&scope.base_revision),
                short_revision(&scope.head_revision),
                short_revision(&pull.base),
                short_revision(&pull.head)
            ),
            None,
            cx,
        );
        false
    }

    /// The pull request is on screen at the revisions that were read.
    pub(super) fn finish_forge_resume(&mut self, cx: &mut Context<Self>) {
        let review = self
            .review
            .resume
            .as_ref()
            .filter(|resume| matches!(resume.review.subject(), SavedSubject::PullRequest(_)))
            .map(|resume| resume.review.clone());
        if let Some(review) = review {
            self.review.resume = None;
            self.reviews.reopened(&KnownReview::key_of(&review));
            self.restore_update_record(&review, cx);
            // The pull request may have moved while the application was closed.
            self.check_for_revisions(false, cx);
        }
    }

    /// State why the review cannot be shown, and bring its draft within reach.
    fn fail_resume(&mut self, reason: String, account: Option<String>, cx: &mut Context<Self>) {
        let Some(resume) = self.review.resume.as_mut() else {
            return;
        };
        self.reviews
            .fail(KnownReview::key_of(&resume.review), reason.clone());
        resume.phase = Phase::Failed { reason, account };
        // The draft belongs to the review, not to the comparison: it is opened
        // from the record, its Findings tab is shown, and nothing in it is touched.
        self.sync_findings(cx);
        self.set_column_tab(super::column::ColumnTab::Findings, cx);
        cx.notify();
    }

    /// Stop bringing the review back. The draft stays saved on this device.
    pub(super) fn leave_resume(&mut self, cx: &mut Context<Self>) {
        if self.review.resume.take().is_some() {
            self.keep_forge_through_restore = false;
            // The review being brought back is no longer this visit's: its
            // draft, marks and threads leave the reader with it.
            self.project_destination(cx);
            self.note_review(cx);
        }
    }

    /// Ask for the review again.
    pub(super) fn retry_resume(&mut self, cx: &mut Context<Self>) {
        let Some(resume) = self.review.resume.as_mut() else {
            return;
        };
        resume.phase = Phase::Waiting;
        match resume.review.subject().clone() {
            SavedSubject::Branch(_) => {
                if let Some(worktree) = resume.worktree.clone() {
                    self.local
                        .update(cx, |local, cx| local.open_location(worktree, cx));
                }
            }
            SavedSubject::PullRequest(_) => {
                if self.extensions.read(cx).forge_opened_address().is_some() {
                    if let Some(resume) = self.review.resume.as_mut() {
                        resume.phase = Phase::Reading;
                    }
                    self.extensions
                        .update(cx, |host, cx| host.retry_forge_open(cx));
                } else {
                    let _ = self.advance_forge_resume(cx);
                }
            }
        }
        cx.notify();
    }

    /// What the reviewer was reading, in words.
    fn resume_subject_words(&self) -> String {
        let Some(resume) = &self.review.resume else {
            return String::new();
        };
        match resume.review.subject() {
            SavedSubject::Branch(branch) => {
                let place = resume
                    .worktree
                    .as_ref()
                    .map(|location| format!(" in {}", location.display()))
                    .unwrap_or_default();
                if proofread_git::is_uncommitted_name(branch.feature.name()) {
                    return format!(
                        "{} on {}{place}",
                        branch.feature.name(),
                        short_revision(branch.target.id()),
                    );
                }
                format!(
                    "{}..{} ({} → {}, {}){place}",
                    branch.target.name(),
                    branch.feature.name(),
                    short_revision(branch.target.id()),
                    short_revision(branch.feature.id()),
                    branch.mode.label().to_lowercase(),
                )
            }
            SavedSubject::PullRequest(pull) => {
                let title = if pull.title.is_empty() {
                    String::new()
                } else {
                    format!("{} ", pull.title)
                };
                format!(
                    "{title}({}), pinned at {} → {}",
                    pull.address,
                    short_revision(&pull.base),
                    short_revision(&pull.head)
                )
            }
        }
    }

    /// The notice for a review that is being brought back or cannot be.
    ///
    /// It names what was being reviewed, says why it is not shown, offers the
    /// retry, and keeps the private draft one control away: the findings carry
    /// the context they were written against, so they can be read without the
    /// diff.
    pub(super) fn render_resume_notice(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let resume = self.review.resume.as_ref()?;
        let subject = self.resume_subject_words();
        let theme = cx.theme();
        let (reason, account) = match &resume.phase {
            Phase::Waiting | Phase::Reading => {
                let text = format!("Reopening {subject} where you left off…");
                return Some(
                    div()
                        .id("proofread-resume-status")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(text.clone())
                        .flex_shrink_0()
                        .px_3()
                        .py_2()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(text)
                        .into_any_element(),
                );
            }
            Phase::Failed { reason, account } => (reason.clone(), account.clone()),
        };
        let text = format!(
            "Could not reopen the review you were reading: {subject}. {reason} \
             Your private findings for it are still saved on this device."
        );
        let mut buttons = gpui_kit::base::h_flex().flex_wrap().gap_2().items_center();
        if let Some(provider) = account {
            buttons = buttons.child(
                Button::new("proofread-resume-connect")
                    .small()
                    .label("Connect account…")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_account_dialog(provider.clone(), window, cx);
                    })),
            );
        }
        buttons = buttons
            .child(
                Button::new("proofread-resume-retry")
                    .small()
                    .label("Try again")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.retry_resume(cx))),
            )
            .child(
                Button::new("proofread-resume-leave")
                    .small()
                    .outline()
                    .label("Leave this review")
                    .tooltip("Stop trying to reopen it. Your private findings stay saved.")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.leave_resume(cx))),
            );
        let findings = self.findings_without_the_diff(window, cx);
        let theme = cx.theme();
        Some(
            div()
                .id("proofread-resume-problem")
                .role(Role::Alert)
                .test_support()
                .aria_label(text.clone())
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .text_size(proofread_theme::SMALL)
                .text_color(theme.danger)
                .child(div().min_w_0().whitespace_normal().child(text))
                .child(buttons)
                .children(findings)
                .into_any_element(),
        )
    }
}

/// The facts a committed branch review may lend to a review still being read:
/// only its own repository, and only while both pinned revisions and the mode
/// are the ones on screen. Another review's facts describe something else.
fn committed_facts(
    kept: &SavedBranch,
    repository: &str,
    request: &BranchRequest,
) -> Option<proofread_comparison::ReviewFacts> {
    let same_subject = kept.repository == repository
        && kept.target.name() == request.base().name()
        && kept.target.id() == request.base().id()
        && kept.feature.name() == request.head().name()
        && kept.feature.id() == request.head().id()
        && kept.mode == request.mode();
    same_subject.then(|| kept.facts.clone()).flatten()
}

/// The reason a pull request could not be opened again, in the words the
/// history region uses, and the account it asks to connect.
fn forge_reason(
    provider: &str,
    failure: &proofread_extensions::ForgeFailure,
) -> (String, Option<String>) {
    let message = failure.message();
    match failure.kind() {
        ForgeFailureKind::AccountRequired => (
            format!("{message} Connect an account to continue."),
            Some(provider.to_owned()),
        ),
        ForgeFailureKind::AccountRejected => (
            format!("{message} Connect the account again with a token it accepts."),
            Some(provider.to_owned()),
        ),
        ForgeFailureKind::Unreachable => (
            format!("{message} Check your connection and try again."),
            None,
        ),
        ForgeFailureKind::NotFound | ForgeFailureKind::TooLarge | ForgeFailureKind::Other => {
            (message.to_owned(), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::committed_facts;
    use proofread_comparison::{BranchComparisonMode, PinnedRevision, ReviewFacts};
    use proofread_git::BranchRequest;
    use proofread_workspace_store::{SavedBranch, SavedRevision};

    fn kept(repository: &str, target: &str, feature: &str) -> SavedBranch {
        SavedBranch {
            repository: repository.to_owned(),
            target: SavedRevision::new("main", target),
            feature: SavedRevision::new("topic", feature),
            mode: BranchComparisonMode::MergeBase,
            on: None,
            shape: None,
            facts: Some(ReviewFacts {
                subject: Some("the committed review".to_owned()),
                ..ReviewFacts::default()
            }),
        }
    }

    fn request(target: &str, feature: &str) -> BranchRequest {
        let mode = BranchComparisonMode::MergeBase;
        BranchRequest::new(
            PinnedRevision::new("main", target),
            PinnedRevision::new("topic", feature),
            mode,
        )
    }

    #[test]
    fn only_the_same_repository_and_pinned_subject_lend_its_facts() {
        let target = "1111111111111111111111111111111111111111";
        let feature = "2222222222222222222222222222222222222222";
        let kept = kept("/work/project/.git", target, feature);
        assert!(
            committed_facts(&kept, "/work/project/.git", &request(target, feature)).is_some(),
            "the same repository at the same pins keeps its facts while reading"
        );
        assert!(
            committed_facts(&kept, "/work/other/.git", &request(target, feature)).is_none(),
            "another repository's facts are not this review's"
        );
        assert!(
            committed_facts(&kept, "/work/project/.git", &request(target, target)).is_none(),
            "another pinned subject's facts are not this review's"
        );
    }
}
