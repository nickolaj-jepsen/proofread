use proofread_comparison::short_revision;

use proofread_extensions::ForgeFailureKind;

use super::accounts::{AccountTask, account_advice};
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

pub(super) struct Resume {
    review: SavedReview,
    worktree: Option<RepositoryLocation>,
    phase: Phase,
}

enum Phase {
    Waiting,
    Reading,
    Failed {
        reason: String,
        account: Option<String>,
    },
}

impl Resume {
    pub(super) fn is_waiting(&self) -> bool {
        matches!(self.phase, Phase::Waiting)
    }
}

impl Proofread {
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
        self.review.column.tab = ColumnTab::from_token(review.tab());
        self.review.resume = Some(Resume {
            review,
            worktree,
            phase: Phase::Waiting,
        });
        if !self.advance_forge_resume(cx) {
            self.project_destination(cx);
        }
    }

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

    pub(super) fn is_resuming(&self) -> bool {
        self.review.resume.is_some()
    }

    pub(super) fn is_resuming_pull_request(&self) -> bool {
        self.review
            .resume
            .as_ref()
            .is_some_and(|resume| matches!(resume.review.subject(), SavedSubject::PullRequest(_)))
    }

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
        let kept = match self.review.committed_review.as_ref()?.subject() {
            SavedSubject::Branch(kept) => kept,
            SavedSubject::PullRequest(_) => return None,
        };
        let repository = self.local.read(cx).summary()?.id().as_str().to_owned();
        committed_facts(kept, &repository, request)
    }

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
                    .with_commits(branch.commits().cloned())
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

    pub(super) fn note_review(&mut self, cx: &mut Context<Self>) {
        let current = self.current_saved_review(cx);
        self.follow_review_with_sidebar(current.is_some(), cx);
        if current == self.review.committed_review {
            return;
        }
        self.review.committed_review = current;
        self.use_copies(cx);
        // The review that kept a plugin running can be the one that was left.
        let this = cx.entity();
        cx.defer(move |cx| this.update(cx, |this, cx| this.stop_unused_plugins(cx)));
        self.persist_workspace(cx);
        self.keep_review_record(cx);
    }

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

    fn land_on_saved_place(&mut self, place: &SavedPlace, cx: &mut Context<Self>) {
        let position = DetailPosition::restored(
            place.file.clone().map(FileId::new),
            place.path.clone(),
            place.change,
        );
        self.detail
            .update(cx, |detail, _| detail.land_next_on(position));
    }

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
        let commits = resume.review.commits().cloned();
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
                self.show_branch_part(request, since, commits, cx);
            }
        }
    }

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
            self.check_for_revisions(false, cx);
        }
    }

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
            self.check_for_revisions(false, cx);
        }
    }

    fn fail_resume(&mut self, reason: String, account: Option<String>, cx: &mut Context<Self>) {
        let Some(resume) = self.review.resume.as_mut() else {
            return;
        };
        self.reviews
            .fail(KnownReview::key_of(&resume.review), reason.clone());
        resume.phase = Phase::Failed { reason, account };
        self.sync_findings(cx);
        self.set_column_tab(super::column::ColumnTab::Findings, cx);
        cx.notify();
    }

    pub(super) fn leave_resume(&mut self, cx: &mut Context<Self>) {
        if self.review.resume.take().is_some() {
            self.keep_forge_through_restore = false;
            self.project_destination(cx);
            self.note_review(cx);
        }
    }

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

    pub(super) fn retry_resume_for_account(&mut self, provider: &str, cx: &mut Context<Self>) {
        let failed = self.review.resume.as_ref().is_some_and(|resume| {
            matches!(&resume.phase, Phase::Failed { account: Some(of), .. } if of == provider)
        });
        if failed {
            self.retry_resume(cx);
        }
    }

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

    pub(super) fn render_resume_notice(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let resume = self.review.resume.as_ref()?;
        let subject = self.resume_subject_words();
        let theme = cx.theme();
        let (reason, account) = match &resume.phase {
            Phase::Waiting if self.lacks_resumed_provider(cx) => {
                return Some(self.render_missing_provider(subject, cx));
            }
            Phase::Waiting | Phase::Reading => {
                let text = format!("Reopening {subject} where you left off…");
                return Some(
                    div()
                        .id("proofread-resume-status")
                        .role(Role::Status)
                        .test_support()
                        .aria_label(text.clone())
                        .flex_shrink_0()
                        .px(proofread_theme::INSET)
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
                        this.open_account(&provider, Some(AccountTask::Resume), window, cx);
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
            .child(leave_button(cx));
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
                .px(proofread_theme::INSET)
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

fn leave_button(cx: &mut Context<Proofread>) -> Button {
    Button::new("proofread-resume-leave")
        .small()
        .outline()
        .label("Leave this review")
        .tooltip("Stop trying to reopen it. Your private findings stay saved.")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.leave_resume(cx)))
}

impl Proofread {
    /// The provider to wait for is of a plugin that is off, or not here.
    fn lacks_resumed_provider(&self, cx: &App) -> bool {
        let Some(resume) = &self.review.resume else {
            return false;
        };
        let SavedSubject::PullRequest(pull) = resume.review.subject() else {
            return false;
        };
        let providers = self.extensions.read(cx).forge_providers();
        !providers.iter().any(|entry| entry.id() == pull.provider)
    }

    /// `subject` names the pull request in full, under the words about it.
    fn render_missing_provider(&self, subject: String, cx: &mut Context<Self>) -> AnyElement {
        // Known while Proofread runs. After a restart only the plugin's code
        // could say what it provides.
        let off = self.review.resume.as_ref().and_then(|resume| {
            let SavedSubject::PullRequest(pull) = resume.review.subject() else {
                return None;
            };
            let host = self.extensions.read(cx);
            let id = host.plugin_of_provider(&pull.provider)?.to_owned();
            (!self.preferences.read(cx).plugin_runs(&id) && host.may_run(&id))
                .then(|| (host.plugin_name(&id), id))
        });
        let number = self.review.resume.as_ref().and_then(|resume| {
            let SavedSubject::PullRequest(pull) = resume.review.subject() else {
                return None;
            };
            crate::review_index::pull_number(&pull.address).map(|number| format!("#{number}"))
        });
        let it = number.as_deref().unwrap_or("it");
        let closed = number.as_deref().unwrap_or("The pull request");
        let text = match &off {
            Some((name, _)) => format!(
                "{closed} is closed because {name} is turned off. Turn it on to open {it} again \
                 where you left off. Your findings are kept."
            ),
            None => format!(
                "{closed} is closed because no plugin that is on can open it. Turn its plugin on \
                 to open {it} again where you left off. Your findings are kept."
            ),
        };
        let open = match off {
            Some((name, id)) => Button::new("proofread-resume-turn-on")
                .label(format!("Turn on {name}"))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.turn_plugin_on(&id, window, cx);
                })),
            None => Button::new("proofread-resume-plugins")
                .label("Open plugins…")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_settings(Some(super::settings_plugins::PLUGINS.into()), window, cx);
                })),
        };
        let theme = cx.theme();
        div()
            .id("proofread-resume-off")
            .role(Role::Status)
            .test_support()
            .aria_label(format!("{text}\n{subject}"))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .px(proofread_theme::INSET)
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_size(proofread_theme::SMALL)
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .child(text)
                    .child(div().text_color(theme.muted_foreground).child(subject)),
            )
            .child(
                gpui_kit::base::h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(open.small())
                    .child(leave_button(cx)),
            )
            .into_any_element()
    }
}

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

fn forge_reason(
    provider: &str,
    failure: &proofread_extensions::ForgeFailure,
) -> (String, Option<String>) {
    let message = failure.message();
    match failure.kind() {
        ForgeFailureKind::AccountRequired
        | ForgeFailureKind::AccountRejected
        | ForgeFailureKind::AccountLimited => (
            format!("{message} {}", account_advice(failure)),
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
