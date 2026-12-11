//! Finish review: the window's side of the agent handoff.
//!
//! The handoff side of the panel is the entity's (`finish_handoff.rs`): it
//! keeps what the last copy or save said and the outcome's typing pause, draws
//! the side, and runs Copy and Save on the document it was pushed. What stays
//! here is what needs the draft, the review on screen or the extension host:
//! which review a handoff describes, which format it is asked of, what the host
//! was last asked, the ticks and the outcome the draft keeps, and the
//! [`HandoffInputs`] the panel draws from.
//!
//! The host is asked to prepare the document again when a tick, the outcome
//! (after the panel's pause in typing), the format or the review changes, and
//! an answer for a request that is no longer the one the panel describes is
//! never previewed, copied or saved.

use proofread_clock::describe_time;
use proofread_comparison::BranchComparisonMode;
use proofread_extensions::{HandoffDocument, HandoffFormat, HandoffState};
use proofread_review::{
    Destination, FindingId, HandoffComparison, HandoffRemote, HandoffRepository, HandoffRequest,
    HandoffRevisions, Inclusion,
};
use proofread_ui_findings::words as finding_words;

use super::finish_handoff::{HandoffInputs, HandoffRow, Subject};
use super::finish_panel::FinishDestination;
use super::*;

/// What the window remembers about handing findings off.
#[derive(Default)]
pub(super) struct HandoffUi {
    /// The format the reviewer chose, when more than one is available.
    format: Option<String>,
    /// What the review on screen is, as the document will say it, or why it
    /// cannot be said. Read when the side is shown and when the review moves.
    subject: Option<Result<Subject, String>>,
    /// The revisions `subject` was read at, so a moved review is noticed
    /// without reading the repository again.
    revisions: Option<HandoffRevisions>,
    /// The format and the request the host was last asked about. It is asked
    /// again only when what the reviewer has decided differs, so a failure is
    /// never retried in a loop.
    asked: Option<(String, HandoffRequest)>,
}

impl Proofread {
    /// How many findings are in the handoff's selection.
    fn selected_for_handoff(&self) -> usize {
        self.review.findings.selected(Destination::Handoff).len()
    }

    /// A tick in the panel: leave the finding out of the handoff, or put it back.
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

    /// The revisions of the review on screen, as a handoff states them, or why
    /// they cannot be stated yet.
    fn handoff_revisions(&self, cx: &App) -> Result<HandoffRevisions, String> {
        if let Some(branch) = &self.review.branch {
            // The review's own comparison, whatever scope is shown.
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

    /// Which repository the review on screen is, in terms a recipient can use.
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

    /// The identity and revisions of the review on screen, as a handoff states
    /// them, or why it cannot be stated yet.
    pub(super) fn handoff_subject(&self, cx: &App) -> Result<Subject, String> {
        let revisions = self.handoff_revisions(cx)?;
        let repository = self.handoff_repository(cx)?;
        Ok((repository, revisions))
    }
    /// The handoff was copied: its findings are handed off, so the next one
    /// starts without them. They stay ticked, with the preview, until the panel
    /// is opened anew.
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

    /// The format the handoff is asked of: the reviewer's choice when there is
    /// one, otherwise the first available.
    fn handoff_format(&self, cx: &App) -> Option<HandoffFormat> {
        let formats = self.extensions.read(cx).handoff_formats();
        self.review
            .handoff
            .format
            .as_ref()
            .and_then(|chosen| formats.iter().find(|format| format.id() == chosen))
            .or_else(|| formats.first())
            .cloned()
    }

    /// The request the panel describes now: the ticked findings, the outcome,
    /// and the review as it was last read.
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
        HandoffRequest::of_draft(
            draft,
            repository,
            revisions,
            &scope.base_revision,
            &scope.head_revision,
        )
        .map_err(|problem| problem.message())
    }

    /// What the host should be asked for: the format and the request, when both
    /// can be had.
    fn wanted_handoff(&self, cx: &App) -> Option<(String, HandoffRequest)> {
        let request = self.desired_handoff().ok()?;
        let format = self.handoff_format(cx)?;
        Some((format.id().to_owned(), request))
    }

    /// The document that answers what the panel describes now, and only that:
    /// an answer for another selection, outcome or review is never returned.
    fn current_handoff(&self, cx: &App) -> Option<HandoffDocument> {
        let wanted = self.desired_handoff().ok()?;
        match self.extensions.read(cx).handoff_state() {
            HandoffState::Ready {
                request, document, ..
            } if *request == wanted => Some(document),
            _ => None,
        }
    }
    /// Whether the panel is open on the handoff side.
    fn handoff_side_open(&self, cx: &App) -> bool {
        let panel = self.review.finish.read(cx);
        panel.is_open() && panel.destination() == FinishDestination::Handoff
    }

    /// The outcome changed: the draft keeps it, and the panel is told whether
    /// it could, and waits for the reviewer to pause.
    pub(super) fn outcome_changed(&mut self, typed: &str, cx: &mut Context<Self>) {
        let kept = self.review.findings.set_outcome(typed).is_ok();
        self.review
            .finish
            .update(cx, |panel, cx| panel.outcome_changed(kept, cx));
        cx.notify();
    }

    /// Forget what the side asked, so it asks afresh when it is shown again
    /// (which is how a failed format is retried).
    pub(super) fn reset_handoff(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.review.handoff;
        state.subject = None;
        state.revisions = None;
        state.asked = None;
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
    }

    /// Let go of the document the host holds, when the side is left or the panel
    /// closes. The ticks and the outcome stay.
    pub(super) fn release_handoff_side(&mut self, cx: &mut Context<Self>) {
        self.review.handoff.asked = None;
        self.review
            .finish
            .update(cx, |panel, _| panel.release_handoff_side());
        self.extensions
            .update(cx, |host, cx| host.release_handoff(cx));
    }

    /// Whether the side shows something other than what the reviewer has
    /// decided since it last asked: the draw then asks.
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
            || state.asked != self.wanted_handoff(cx)
            || self.review.finish.read(cx).handoff_previewed() != shown
    }

    /// Make the format prepare what the panel describes now, and show it in the
    /// preview only once it is the answer to exactly that.
    pub(super) fn advance_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.handoff_side_open(cx) || self.review.finish.read(cx).handoff_typing_pending() {
            return;
        }
        self.review.handoff.revisions = self.handoff_revisions(cx).ok();
        self.review.handoff.subject = Some(self.handoff_subject(cx));
        let wanted = self.wanted_handoff(cx);
        if self.review.handoff.asked != wanted {
            match &wanted {
                Some((format, request)) => {
                    let (format, request) = (format.clone(), request.clone());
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

    /// Open Finish review on the handoff side, or say why there is nothing to
    /// hand off.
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

    /// Choose the next available format. Only offered when there are several.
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
        self.review.handoff.format = Some(formats[(at + 1) % formats.len()].id().to_owned());
        self.review
            .finish
            .update(cx, |panel, _| panel.clear_handoff_note());
        self.advance_handoff(window, cx);
    }

    /// What the handoff side draws and decides on that the window holds.
    pub(super) fn handoff_inputs(&self, cx: &App) -> HandoffInputs {
        let host = self.extensions.read(cx);
        let provider = self.opened_provider_title(cx);
        let rows = self
            .review
            .findings
            .draft()
            .map(|draft| {
                draft
                    .findings()
                    .iter()
                    .map(|finding| {
                        let id = finding.id().clone();
                        let ticked = self
                            .review
                            .findings
                            .inclusion(Destination::Handoff, &id)
                            .is_some_and(|state| state == Inclusion::In);
                        // A handoff records no delivery, so a finding the forge
                        // has is as good as any; a line that was not found is
                        // quoted as it was written.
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
                                "Its line was not found in the updated review, so it cannot go \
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
            writing_open: self.writing_is_open(),
            // Words kept with Esc are not a finding, and a review that still
            // holds them is not finished: the receipt says so, while a handoff
            // with findings to carry is unaffected.
            unsaved_draft: !self.review.findings.unsaved_places().is_empty(),
            // A local branch review is finished by its coverage, so the panel is
            // told what coverage says of it, and whether what is on screen is the
            // whole review: a branch narrowed to what is new since last time has
            // marks only for that part.
            local: self.review.branch.is_some(),
            narrowed: self
                .review
                .branch
                .as_ref()
                .is_some_and(|branch| branch.scoped()),
            covered: self.review.coverage.progress(),
            back_to_repository: self.local.read(cx).summary().is_some(),
        }
    }
}
