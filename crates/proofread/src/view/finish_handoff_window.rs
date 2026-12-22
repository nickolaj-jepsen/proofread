use std::sync::Arc;

use proofread_clock::describe_time;
use proofread_comparison::BranchComparisonMode;
use proofread_extensions::{ForgeCommits, HandoffDocument, HandoffFormat, HandoffState};
use proofread_preferences::{HANDOFF_FOLDER, HANDOFF_FORMAT};
use proofread_review::{
    Destination, FindingId, HandoffCommit, HandoffCommits, HandoffComparison, HandoffRemote,
    HandoffRepository, HandoffRequest, HandoffRevisions, Inclusion, MissingCommits,
};
use proofread_ui_findings::words as finding_words;

use super::finish_handoff::{CommitsProblem, HandoffInputs, HandoffRow, Subject};
use super::finish_panel::FinishDestination;
use super::*;

#[derive(Default)]
pub(super) struct HandoffUi {
    format: Option<SwitchedFormat>,
    subject: Option<Result<Subject, String>>,
    revisions: Option<HandoffRevisions>,
    commits: Commits,
    has_asked_for_commits: bool,
    /// What the host was last asked about. It is asked again only when what
    /// the reviewer has decided differs, so a failure is never retried in a
    /// loop.
    asked: Option<Asked>,
}

/// What is known of the commits of the change.
#[derive(Default, PartialEq)]
enum Commits {
    /// The format does not list them.
    #[default]
    Unwanted,
    Loading,
    Read(Arc<HandoffCommits>),
    Unsupported,
    Failed(String),
}

#[derive(PartialEq)]
struct Asked {
    format: String,
    request: HandoffRequest,
    /// The plugins' settings as they were: they decide the document too.
    settings: u64,
}

/// Chosen in the panel for this review, over the setting as it was then.
struct SwitchedFormat {
    id: String,
    over: Option<String>,
}

impl Proofread {
    /// A format set in the settings after one was chosen in the panel counts.
    pub(super) fn follow_handoff_format(&mut self, cx: &App) {
        let set = self.preferences.read(cx).get(&HANDOFF_FORMAT);
        self.review
            .handoff
            .format
            .take_if(|switched| switched.over != set);
    }

    fn selected_for_handoff(&self) -> usize {
        self.review.findings.selected(Destination::Handoff).len()
    }

    pub(super) fn toggle_handoff_tick(&mut self, id: &FindingId, cx: &mut Context<Self>) {
        let result = match self.review.findings.inclusion(Destination::Handoff, id) {
            Some(Inclusion::In) => self.review.findings.leave_out(Destination::Handoff, id),
            Some(Inclusion::LeftOut) => self.review.findings.put_in(Destination::Handoff, id),
            _ => return,
        };
        if result.is_ok() {
            self.review
                .finish
                .update(cx, |panel, _| panel.clear_handoff_note());
        }
        cx.notify();
    }

    fn handoff_revisions(&self, cx: &App) -> Result<HandoffRevisions, String> {
        if let Some(branch) = &self.review.branch {
            let Some(ready) = branch.own_comparison() else {
                return Err("The comparison is still being read.".to_owned());
            };
            let comparison = match ready.mode() {
                BranchComparisonMode::MergeBase => HandoffComparison::MergeBaseToHead,
                BranchComparisonMode::TipToTip => HandoffComparison::TipToTip,
            };
            return Ok(HandoffRevisions {
                comparison,
                base: ready.base().clone(),
                head: ready.head().clone(),
                merge_base: ready.merge_base().map(str::to_owned),
                since: branch
                    .since()
                    .filter(|since| since.shown)
                    .map(|since| since.from.clone()),
            });
        }
        if !matches!(&self.active, Some(ActiveSource::Forge { .. })) {
            return Err(
                "Findings are written in a branch review or a pull request. \
                        Open one first."
                    .to_owned(),
            );
        }
        let host = self.extensions.read(cx);
        let Some(reviews) = host.forge_reviews() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let Some(review) = reviews.reviews().first() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let metadata = review.metadata();
        let revision = |role: &str| {
            metadata
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().clone())
        };
        let (Some(base), Some(head)) = (revision("Base"), revision("Head")) else {
            return Err("The pull request does not name its revisions.".to_owned());
        };
        Ok(HandoffRevisions {
            comparison: HandoffComparison::MergeBaseToHead,
            base,
            head,
            merge_base: revision("Merge base").map(|revision| revision.id().to_owned()),
            since: None,
        })
    }

    fn handoff_commits(&self, cx: &App) -> Commits {
        let host = self.extensions.read(cx);
        let is_listed = self
            .handoff_format(cx)
            .is_some_and(|format| host.lists_commits(&format));
        if !is_listed {
            return Commits::Unwanted;
        }
        let commit = |id: &str, subject: &str, author: &str| HandoffCommit {
            id: id.to_owned(),
            subject: subject.to_owned(),
            author: author.to_owned(),
        };
        let read = |listed: Vec<HandoffCommit>, missing: Option<MissingCommits>| {
            Commits::Read(Arc::new(HandoffCommits { listed, missing }))
        };
        if let Some(branch) = &self.review.branch {
            let Some(ready) = branch.own_comparison() else {
                return Commits::Loading;
            };
            return read(
                ready
                    .commits()
                    .iter()
                    .map(|it| commit(it.id(), it.subject(), it.author()))
                    .collect(),
                ready.commits_truncated().then_some(MissingCommits::Older),
            );
        }
        match host.forge_commits() {
            None | Some(ForgeCommits::Loading) => Commits::Loading,
            // A forge lists the oldest first, and stops before the newest.
            Some(ForgeCommits::Loaded(list)) => read(
                list.commits()
                    .iter()
                    .rev()
                    .map(|it| commit(it.id(), it.subject(), it.author()))
                    .collect(),
                list.truncated().then_some(MissingCommits::Newer),
            ),
            Some(ForgeCommits::Failed(failure)) => Commits::Failed(failure.message().to_owned()),
            Some(ForgeCommits::Unsupported) => Commits::Unsupported,
        }
    }

    /// Asks for the commits of a pull request if the format lists them. After a
    /// failure they are asked for once more each time the panel is opened.
    fn read_handoff_commits(&mut self, cx: &mut Context<Self>) {
        let is_forge = matches!(&self.active, Some(ActiveSource::Forge { .. }));
        if !is_forge || self.handoff_commits(cx) == Commits::Unwanted {
            return;
        }
        let was_asked = std::mem::replace(&mut self.review.handoff.has_asked_for_commits, true);
        self.extensions
            .update(cx, |host, cx| match host.forge_commits() {
                None => host.show_forge_commits(cx),
                Some(ForgeCommits::Failed(_)) if !was_asked => host.refresh_forge_commits(cx),
                _ => {}
            });
    }

    pub(super) fn retry_handoff_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.handoff.has_asked_for_commits = false;
        self.advance_handoff(window, cx);
    }

    fn handoff_repository(&self, cx: &App) -> Result<HandoffRepository, String> {
        if self.review.branch.is_some() {
            let Some(summary) = self.local.read(cx).summary() else {
                return Err("The repository is not open.".to_owned());
            };
            // A repository on this machine is read as the handoff is
            // prepared, so a remote added since it opened is named. A remote
            // repository's were read in the background when it opened, and
            // are never waited for here.
            let remotes = if self.local.read(cx).host().is_remote() {
                let key = self.repository_key(cx);
                let Some(remotes) = key.as_ref().and_then(|key| self.waiting.remotes_of(key))
                else {
                    if let Some(problem) = key.and_then(|key| self.waiting.remotes_problem(&key)) {
                        return Err(format!(
                            "The repository's remotes could not be read. {problem}"
                        ));
                    }
                    return Err("The repository's remotes are not read yet.".to_owned());
                };
                remotes.to_vec()
            } else {
                proofread_git::read_remotes(summary.path())
            };
            let remotes = remotes
                .into_iter()
                .map(|remote| HandoffRemote {
                    name: remote.name,
                    url: remote.url,
                })
                .collect();
            return Ok(HandoffRepository::Local {
                name: summary.repository_name(),
                remotes,
            });
        }
        let Some(ActiveSource::Forge { provider }) = &self.active else {
            return Err(
                "Findings are written in a branch review or a pull request. \
                        Open one first."
                    .to_owned(),
            );
        };
        let host = self.extensions.read(cx);
        let Some(reviews) = host.forge_reviews() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let Some(review) = reviews.reviews().first() else {
            return Err("The pull request is not shown yet.".to_owned());
        };
        let metadata = review.metadata();
        let forge = host
            .forge_providers()
            .into_iter()
            .find(|entry| entry.id() == provider)
            .map_or_else(|| provider.clone(), |entry| entry.title().to_owned());
        // The host namespaces a review's identity by its provider; the forge's
        // own `owner/repo#number` is what a recipient can use.
        let identity = metadata.id().as_str();
        let identity = identity
            .strip_prefix(&format!("forge/{provider}/review/"))
            .unwrap_or(identity);
        let (repository, number) = match identity.rsplit_once('#') {
            Some((repository, number)) => (repository.to_owned(), number.parse().ok()),
            None => (identity.to_owned(), None),
        };
        Ok(HandoffRepository::PullRequest {
            forge,
            repository,
            number,
            title: metadata.title().to_owned(),
            url: host.forge_opened_address().map(|(_, url)| url),
        })
    }

    pub(super) fn handoff_subject(&self, cx: &App) -> Result<Subject, String> {
        let revisions = self.handoff_revisions(cx)?;
        let repository = self.handoff_repository(cx)?;
        Ok((repository, revisions))
    }
    pub(super) fn mark_handoff_copied(&mut self) {
        let handed: Vec<_> = self
            .review
            .findings
            .selected(Destination::Handoff)
            .iter()
            .map(|finding| finding.id().clone())
            .collect();
        self.review
            .findings
            .mark_handed_off(&handed, proofread_clock::now());
        for id in &handed {
            let _ = self.review.findings.put_in(Destination::Handoff, id);
        }
    }

    fn handoff_format(&self, cx: &App) -> Option<HandoffFormat> {
        let formats = self.extensions.read(cx).handoff_formats();
        let preferred = self.preferences.read(cx).get(&HANDOFF_FORMAT);
        let switched = self.review.handoff.format.as_ref();
        [switched.map(|format| &format.id), preferred.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|chosen| formats.iter().find(|format| format.id() == chosen))
            .or_else(|| formats.first())
            .cloned()
    }

    fn desired_handoff(&self) -> Result<HandoffRequest, String> {
        let Some(subject) = &self.review.handoff.subject else {
            return Err("The handoff is not prepared yet.".to_owned());
        };
        let (repository, revisions) = subject.clone()?;
        let (Some(draft), Some(scope)) =
            (self.review.findings.draft(), self.review.findings.scope())
        else {
            return Err("There is no draft to hand off.".to_owned());
        };
        let commits = match &self.review.handoff.commits {
            Commits::Loading => return Err("The commits are still being read.".to_owned()),
            Commits::Read(commits) => Some(commits.clone()),
            Commits::Unwanted | Commits::Unsupported | Commits::Failed(_) => None,
        };
        HandoffRequest::of_draft(
            draft,
            repository,
            revisions,
            &scope.base_revision,
            &scope.head_revision,
        )
        .map(|request| request.with_commits(commits))
        .map_err(|problem| problem.message())
    }

    fn wanted_handoff(&self, cx: &App) -> Option<Asked> {
        let request = self.desired_handoff().ok()?;
        let format = self.handoff_format(cx)?;
        Some(Asked {
            format: format.id().to_owned(),
            request,
            settings: self.extensions.read(cx).settings_revision(),
        })
    }

    fn current_handoff(&self, cx: &App) -> Option<HandoffDocument> {
        let wanted = self.desired_handoff().ok()?;
        match self.extensions.read(cx).handoff_state() {
            HandoffState::Ready {
                request, document, ..
            } if *request == wanted => Some(document),
            _ => None,
        }
    }
    fn handoff_side_open(&self, cx: &App) -> bool {
        let panel = self.review.finish.read(cx);
        panel.is_open() && panel.destination() == FinishDestination::Handoff
    }

    /// The plugin that writes the handoff on screen.
    pub(super) fn shown_handoff_plugin(&self, cx: &App) -> Option<String> {
        if !self.handoff_side_open(cx) {
            return None;
        }
        Some(self.handoff_format(cx)?.plugin().to_owned())
    }

    pub(super) fn outcome_changed(&mut self, typed: &str, cx: &mut Context<Self>) {
        let kept = self.review.findings.set_outcome(typed).is_ok();
        self.review
            .finish
            .update(cx, |panel, cx| panel.outcome_changed(kept, cx));
        cx.notify();
    }

    pub(super) fn reset_handoff(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.review.handoff;
        state.subject = None;
        state.revisions = None;
        state.commits = Commits::Unwanted;
        state.has_asked_for_commits = false;
        state.asked = None;
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
    }

    pub(super) fn release_handoff_side(&mut self, cx: &mut Context<Self>) {
        self.review.handoff.asked = None;
        self.review.handoff.has_asked_for_commits = false;
        self.review
            .finish
            .update(cx, |panel, _| panel.release_handoff_side());
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
    }

    pub(super) fn handoff_is_stale(&self, cx: &App) -> bool {
        if !self.handoff_side_open(cx) || self.review.finish.read(cx).handoff_typing_pending() {
            return false;
        }
        let state = &self.review.handoff;
        let shown = self
            .current_handoff(cx)
            .map(|document| document.text().to_owned())
            .unwrap_or_default();
        state.subject.is_none()
            || state.revisions != self.handoff_revisions(cx).ok()
            || state.commits != self.handoff_commits(cx)
            || state.asked != self.wanted_handoff(cx)
            || self.review.finish.read(cx).handoff_previewed() != shown
    }

    pub(super) fn advance_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.handoff_side_open(cx) || self.review.finish.read(cx).handoff_typing_pending() {
            return;
        }
        self.review.handoff.revisions = self.handoff_revisions(cx).ok();
        self.review.handoff.subject = Some(self.handoff_subject(cx));
        self.read_handoff_commits(cx);
        self.review.handoff.commits = self.handoff_commits(cx);
        let wanted = self.wanted_handoff(cx);
        if self.review.handoff.asked != wanted {
            match &wanted {
                Some(asked) => {
                    let (format, request) = (asked.format.clone(), asked.request.clone());
                    self.extensions.update(cx, |host, cx| {
                        let _ = host.prepare_handoff(&format, request, cx);
                    });
                }
                None => self
                    .extensions
                    .update(cx, |host, cx| host.release_handoff(cx)),
            }
            self.review.handoff.asked = wanted;
        }
        let text = self
            .current_handoff(cx)
            .map(|document| document.text().to_owned())
            .unwrap_or_default();
        if self.review.finish.read(cx).handoff_previewed() != text {
            self.review
                .finish
                .update(cx, |panel, cx| panel.show_preview(text, window, cx));
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn open_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_findings(cx);
        if self.review.findings.draft().is_none() {
            self.review.findings.say(
                "Findings are written in a branch review or a pull request. Open one \
                 first.",
            );
            cx.notify();
            return;
        }
        self.open_finish_panel_on(FinishDestination::Handoff, window, cx);
    }

    pub(super) fn next_handoff_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let formats = self.extensions.read(cx).handoff_formats();
        if formats.len() < 2 {
            return;
        }
        let current = self.handoff_format(cx).map(|format| format.id().to_owned());
        let at = formats
            .iter()
            .position(|format| Some(format.id()) == current.as_deref())
            .unwrap_or(0);
        self.review.handoff.format = Some(SwitchedFormat {
            id: formats[(at + 1) % formats.len()].id().to_owned(),
            over: self.preferences.read(cx).get(&HANDOFF_FORMAT),
        });
        self.review
            .finish
            .update(cx, |panel, _| panel.clear_handoff_note());
        self.advance_handoff(window, cx);
    }

    pub(super) fn handoff_inputs(&self, cx: &App) -> HandoffInputs {
        let host = self.extensions.read(cx);
        let provider = self.opened_provider_title(cx);
        let rows = self
            .review
            .findings
            .draft()
            .map(|draft| {
                let held = self.review.findings.held();
                draft
                    .findings()
                    .iter()
                    .map(|finding| {
                        let id = finding.id().clone();
                        let ticked = draft.inclusion(Destination::Handoff, &id, &held)
                            == Some(Inclusion::In);
                        let mut notes = Vec::new();
                        if let Some((record, _)) = self.review.findings.standing(&id).sent.last() {
                            notes.push(format!(
                                "Already on {provider}, sent {}. A handoff is separate: tick it \
                                 as you like.",
                                describe_time(record.at())
                            ));
                        }
                        if finding.is_unmatched() {
                            notes.push(
                                "Its line was not found in this review, so it cannot go \
                                 to GitHub; the handoff quotes it as it was written."
                                    .to_owned(),
                            );
                        }
                        HandoffRow {
                            place: finding_words::place(finding),
                            text: finding.text().to_owned(),
                            id,
                            ticked,
                            notes,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        HandoffInputs {
            formats: host.handoff_formats().len(),
            folder: self.preferences.read(cx).get(&HANDOFF_FOLDER),
            format: self.handoff_format(cx),
            subject: match &self.review.handoff.subject {
                Some(Ok(subject)) => Some(subject.clone()),
                _ => None,
            },
            behind: self
                .review
                .revisions
                .behind()
                .map(|behind| behind.text(&provider)),
            rows,
            selected: self.selected_for_handoff(),
            document: self.current_handoff(cx),
            failure: match host.handoff_state() {
                HandoffState::Failed { message, .. } => Some(message),
                _ => None,
            },
            unprepared: self.desired_handoff().err(),
            commits: match &self.review.handoff.commits {
                Commits::Failed(why) => Some(CommitsProblem::Failed(why.clone())),
                Commits::Unsupported => Some(CommitsProblem::Unsupported(provider.clone())),
                _ => None,
            },
            writing_open: self.writing_is_open(),
            unsaved_draft: !self.review.findings.unsaved_places().is_empty(),
            local: self.review.branch.is_some(),
            narrowed: self
                .review
                .branch
                .as_ref()
                .is_some_and(|branch| branch.shows_since()),
            covered: self.review.coverage.whole_progress(),
            back_to_repository: self.local.read(cx).summary().is_some(),
        }
    }
}
