//! A review that fell behind its source, and updating it on request.
//!
//! The review on screen is pinned: nothing that happens in the repository or on
//! the forge afterwards moves what the reviewer reads. This module notices that
//! it happened, says so in a notice that takes nothing from the reviewer, and
//! — only when asked — replaces the review in one step with the newer one,
//! carrying every private finding and the reading position along.
//!
//! Noticing never writes anything: a local check reads references and the
//! commit graph, and a pull request check is one GET through the host.

use std::time::Duration;

use gpui_kit::SharedString;

use proofread_comparison::{BranchComparison, PinnedRevision};
use proofread_extensions::{ForgeUpdate, RevisionCheck};
use proofread_git::{BranchRequest, TipMove};
use proofread_review::ComparisonContext;
use proofread_workspace_store::SavedSince;

use super::*;
use crate::local_git::LocalGitEvent;
use crate::revisions::{Applied, Behind, Move, MoveKind, Origin, Progress, plan_update};
use proofread_ui_reader::detail::DetailPosition;
use proofread_ui_reader::presentation::ComparisonPresentation;

/// How often the workspace looks at the branches of the review on screen.
///
/// The look is two reference lookups, so a branch that moves is announced
/// within this interval, or at once when the window is activated or the
/// reviewer asks.
pub(crate) const LOCAL_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// How many local intervals pass between looks at a pull request. A pull
/// request is a request to the forge, so it is asked about far less often: one
/// GET per minute while it is on screen.
pub(crate) const FORGE_CHECK_EVERY: u32 = 12;

/// A revision's name and full id.
type NamedId = (String, String);

/// An update that has been asked for and has not been read yet.
pub(crate) enum PendingUpdate {
    /// A local branch review at its new pins.
    Branch {
        request: BranchRequest,
        from: (String, String),
        /// What is new since the head this update leaves, when the feature
        /// moved: the scope the updated review offers.
        since: Option<Box<SavedSince>>,
    },
    /// A pull request at the revisions the forge now has.
    Forge,
}

impl Proofread {
    /// The workspace's slow clock: called every [`LOCAL_CHECK_INTERVAL`].
    pub(super) fn on_revision_tick(&mut self, cx: &mut Context<Self>) {
        self.revision_ticks = self.revision_ticks.wrapping_add(1);
        if self.review.branch.is_some() || self.revision_ticks.is_multiple_of(FORGE_CHECK_EVERY) {
            self.check_for_revisions(false, cx);
        }
    }

    /// Whether a review is on screen that can be behind its source.
    pub(super) fn reviewing_a_moving_source(&self, cx: &App) -> bool {
        if self.review.resume.is_some() {
            return false;
        }
        if let Some(branch) = &self.review.branch {
            return branch.ready_comparison().is_some();
        }
        matches!(self.active, Some(ActiveSource::Forge { .. }))
            && self.extensions.read(cx).forge_is_opening()
            && self.extensions.read(cx).forge_reviews().is_some()
    }

    /// Look for a newer revision of the review on screen.
    ///
    /// `explicit` is the reviewer's own command: it answers even when nothing
    /// is newer. A check never changes what is on screen.
    pub(crate) fn check_for_revisions(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if !self.reviewing_a_moving_source(cx) || self.review.pending_update.is_some() {
            return;
        }
        if explicit {
            self.review.revisions.explicit = true;
            self.review.revisions.checked = None;
        }
        if let Some(branch) = &self.review.branch {
            let (base, head) = (
                branch.request().base().clone(),
                branch.request().head().clone(),
            );
            if explicit {
                self.review.revisions.check = Progress::Working;
            }
            let started = self
                .local
                .update(cx, |local, cx| local.check_tips(base, head, cx));
            if let Err(problem) = started {
                self.review.revisions.check =
                    Progress::Failed(format!("Could not check for new revisions: {problem}"));
                self.review.revisions.explicit = false;
            }
        } else {
            self.check_forge_revisions(explicit, cx);
        }
        cx.notify();
    }

    /// What a local look found.
    pub(super) fn on_tips_checked(
        &mut self,
        base: &PinnedRevision,
        head: &PinnedRevision,
        result: Result<proofread_git::BranchTips, String>,
        cx: &mut Context<Self>,
    ) {
        // Only the review that was looked up still counts.
        let Some(branch) = &self.review.branch else {
            return;
        };
        if branch.request().base() != base || branch.request().head() != head {
            return;
        }
        if self.review.pending_update.is_some() {
            return;
        }
        let explicit = std::mem::take(&mut self.review.revisions.explicit);
        let tips = match result {
            Ok(tips) => tips,
            Err(problem) => {
                self.review.revisions.check =
                    Progress::Failed(format!("Could not check for new revisions: {problem}"));
                cx.notify();
                return;
            }
        };
        let mut moves = Vec::new();
        for (role, pinned, tip) in [
            ("feature branch", head, tips.head()),
            ("target branch", base, tips.base()),
        ] {
            let (to, kind) = match tip {
                TipMove::Same => continue,
                TipMove::Moved { to, new_commits } => (
                    Some(to.clone()),
                    match new_commits {
                        Some(count) => MoveKind::Commits(*count),
                        None => MoveKind::Rewritten,
                    },
                ),
                TipMove::Gone => (None, MoveKind::Deleted),
            };
            moves.push(Move {
                role,
                name: pinned.name().to_owned(),
                from: pinned.id().to_owned(),
                to,
                kind,
            });
        }
        if moves.is_empty() {
            self.review.revisions.found(None);
            if explicit {
                self.review.revisions.checked = Some(
                    "Checked just now: the branches are where this review is pinned.".to_owned(),
                );
            }
        } else {
            self.review.revisions.found(Some(Behind {
                origin: Origin::Local,
                moves,
            }));
        }
        if self.review.new_since {
            // *New since your last review* is Update review, then the scope.
            if self.review.revisions.behind().is_some() {
                self.update_review(cx);
            } else {
                self.set_review_scope(true, cx);
            }
            self.review.new_since = false;
        }
        cx.notify();
    }

    /// Go on with *New since your last review* once the review is read: look
    /// where its branches are, so it is updated to them.
    pub(super) fn continue_new_since(&mut self, cx: &mut Context<Self>) {
        if self.review.new_since && self.reviewing_a_moving_source(cx) {
            self.check_for_revisions(false, cx);
        }
    }

    /// Clear what the last check or update said that is not the gap itself: the
    /// answer of a check that found nothing, and a failed update. The gap, when
    /// there is one, stays announced until the review is updated.
    pub(super) fn dismiss_revision_notice(&mut self, cx: &mut Context<Self>) {
        self.review.revisions.checked = None;
        if matches!(self.review.revisions.update, Progress::Failed(_)) {
            self.review.revisions.update = Progress::Idle;
        }
        cx.notify();
    }

    /// Forget what the last update marked: the markers are about that update
    /// alone.
    pub(super) fn clear_update_marks(&mut self, cx: &mut Context<Self>) {
        self.review.revisions.applied = None;
        self.detail.update(cx, |detail, cx| {
            detail.set_updated_paths(Default::default(), cx)
        });
        self.note_review(cx);
        cx.notify();
    }

    /// Why an update cannot start while words are being written, if it cannot.
    ///
    /// The decision: an update never takes an editor away or rewrites what it
    /// holds, so it waits until the reviewer has saved or cancelled it. The
    /// words stay exactly where they are.
    fn unsaved_words(&self) -> Option<&'static str> {
        if self.composer_open() {
            return Some(
                "Close the finding you are writing before updating the review. Esc keeps what \
                 you typed: nothing is lost.",
            );
        }
        if self.discussion_editor_open() {
            return Some(
                "Close the reply you are writing before updating the review. Your reply is kept \
                 on this device.",
            );
        }
        None
    }

    /// The Update review command.
    pub(super) fn update_review(&mut self, cx: &mut Context<Self>) {
        let Some(behind) = self.review.revisions.behind().cloned() else {
            self.review.revisions.refused =
                Some("This review is up to date: there is nothing to update to.".to_owned());
            cx.notify();
            return;
        };
        if !behind.is_updatable() {
            self.review.revisions.refused = Some(
                "A branch of this review was deleted, so there is nothing to update to.".to_owned(),
            );
            cx.notify();
            return;
        }
        if self.review.pending_update.is_some() {
            return;
        }
        if let Some(why) = self.unsaved_words() {
            self.review.revisions.refused = Some(why.to_owned());
            cx.notify();
            return;
        }
        self.review.revisions.refused = None;
        match behind.origin {
            Origin::Local => self.start_local_update(&behind, cx),
            Origin::Forge => self.start_forge_update(&behind, cx),
        }
        cx.notify();
    }

    fn start_local_update(&mut self, behind: &Behind, cx: &mut Context<Self>) {
        let Some(branch) = &self.review.branch else {
            return;
        };
        let current = branch.request().clone();
        let moved = |role: &str, pinned: &PinnedRevision| {
            behind
                .moves
                .iter()
                .find(|moved| moved.role == role)
                .and_then(|moved| moved.to.as_deref())
                .map_or_else(
                    || pinned.clone(),
                    |to| PinnedRevision::new(pinned.name(), to),
                )
        };
        let request = BranchRequest::new(
            moved("target branch", current.base()),
            moved("feature branch", current.head()),
            current.mode(),
        )
        .with_on(current.on().map(str::to_owned))
        .with_shape(current.shape().cloned());
        // "Your last read" is the head this update leaves. The scope is on
        // when *New since* asked for it, or stays as it was.
        let shown = self.review.new_since || branch.scoped();
        let since = behind
            .moves
            .iter()
            .find(|moved| moved.role == "feature branch" && moved.to.is_some())
            .map(|moved| SavedSince {
                from: moved.from.clone(),
                commits: match moved.kind {
                    MoveKind::Commits(count) => count,
                    _ => 0,
                },
                rewritten: matches!(moved.kind, MoveKind::Rewritten),
                shown,
            })
            .map(Box::new);
        self.review.pending_update = Some(PendingUpdate::Branch {
            request: request.clone(),
            from: (
                current.base().id().to_owned(),
                current.head().id().to_owned(),
            ),
            since,
        });
        self.review.revisions.update = Progress::Working;
        let started = self.local.update(cx, |local, cx| {
            local.request_branch(request, self.visit, cx)
        });
        if let Err(problem) = started {
            self.fail_update(format!("The review could not be updated: {problem}"));
        }
    }

    /// Give up an update that was asked for and has not been applied.
    pub(super) fn fail_update(&mut self, message: String) {
        self.review.pending_update = None;
        self.review.revisions.update = Progress::Failed(message);
    }

    /// Forget an update that a newer request made moot.
    pub(super) fn cancel_update(&mut self) {
        if self.review.pending_update.take().is_some() {
            self.review.revisions.update = Progress::Idle;
        }
    }

    /// The local capability answered an update's read, or failed it.
    ///
    /// Returns whether the answer was the update's own.
    pub(super) fn on_update_read(&mut self, event: &LocalGitEvent, cx: &mut Context<Self>) -> bool {
        let Some(PendingUpdate::Branch {
            request: pending,
            from,
            since,
        }) = &self.review.pending_update
        else {
            return false;
        };
        let (pending, from, since) = (pending.clone(), from.clone(), since.as_deref().cloned());
        match event {
            LocalGitEvent::BranchPrepared {
                request,
                review,
                presentation,
            } if request == &pending => {
                self.apply_branch_update(
                    pending,
                    from,
                    since,
                    (**review).clone(),
                    (**presentation).clone(),
                    cx,
                );
                true
            }
            LocalGitEvent::BranchPreparationFailed { request, message } if request == &pending => {
                self.fail_update(format!(
                    "The review could not be updated: {message} It is still at the revisions you were reading."
                ));
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Replace the review on screen with the updated one, in one step.
    fn apply_branch_update(
        &mut self,
        request: BranchRequest,
        from: (String, String),
        since: Option<SavedSince>,
        review: BranchComparison,
        presentation: ComparisonPresentation,
        cx: &mut Context<Self>,
    ) {
        let comparison = review.comparison().clone();
        // The update compares the review's own comparison, whatever scope is
        // shown.
        let (old, place) = {
            let detail = self.detail.read(cx);
            let own = self
                .review
                .branch
                .as_ref()
                .and_then(|branch| branch.own_comparison())
                .map(|own| own.comparison().clone());
            (own, detail.position())
        };
        let plan = {
            let place = place
                .as_ref()
                .and_then(|place| Some((place.file()?, place.path()?, place.change())));
            plan_update(old.as_ref(), place, &comparison)
        };
        let covered_left = self.covered_files_leaving(&comparison, cx);
        let against = ComparisonContext::new(&comparison, request.base().id(), request.head().id());
        self.review
            .findings
            .carry_forward(&comparison, &against, self.is_forge_review());
        let mut notes = plan.notes.clone();
        notes.extend(crate::findings::released_words(
            self.review.findings.released_by_update(),
        ));

        let mut next = BranchReview::preparing(request.clone(), since);
        let scoped = next.scoped();
        if scoped {
            next.keep_own(review);
        } else {
            next.ready(review);
        }
        let shown_id = next.shown_request().comparison_id();
        self.review.branch = Some(next);
        self.selected = Some(shown_id.clone());
        self.review.pending_update = None;
        self.review.revisions.updated(Applied {
            roles: ("target", "feature"),
            from,
            to: (
                request.base().id().to_owned(),
                request.head().id().to_owned(),
            ),
            changed: plan.changed.clone(),
            left: plan.left,
            covered_left,
            notes,
        });
        let landing = plan
            .landing
            .map(|(file, path, change)| DetailPosition::restored(Some(file), Some(path), change));
        let changed = plan.changed;
        self.detail.update(cx, |detail, cx| {
            if scoped {
                // The scope's comparison is read next and shown when it lands.
                detail.begin_comparison(&shown_id, cx);
            } else {
                if let Some(landing) = landing {
                    detail.land_next_on(landing);
                }
                detail.carry_visit_into(&comparison);
                detail.show_prepared(&comparison, presentation, cx);
            }
            detail.set_updated_paths(changed, cx);
        });
        if scoped {
            self.read_branch(cx);
        }
        // The updated comparison is what the reader now holds: marks, threads
        // and the draft follow its new pins in this turn.
        self.project_destination(cx);
        self.note_review(cx);
        cx.notify();
    }

    /// What the header says about revisions: the announcement, the quiet
    /// indication that the review is behind, and what the last update did.
    /// The title of the provider that opened the review on screen when it
    /// cannot say where the review is now, so there is no update to check for.
    pub(super) fn revision_check_unsupported_by(&self, cx: &App) -> Option<String> {
        self.opened_provider(cx)
            .filter(|entry| !entry.supports(proofread_extensions::ForgeCapability::Revisions))
            .map(|entry| entry.title().to_owned())
    }

    /// What the review says about the update it last made, as a note in the
    /// list column's footer, with the way to clear its markers.
    pub(super) fn render_revision_summary(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let applied = self.review.revisions.applied.as_ref()?;
        Some(self.render_applied(applied, cx))
    }

    fn notice_row(
        id: &'static str,
        text: String,
        full: Option<String>,
        alert: bool,
        cx: &App,
    ) -> impl gpui_kit::ParentElement + gpui_kit::IntoElement + gpui_kit::Styled + use<> {
        let theme = cx.theme();
        div()
            .id(id)
            .role(if alert { Role::Alert } else { Role::Status })
            .test_support()
            .aria_label(text.clone())
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_0p5()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_size(proofread_theme::SMALL)
            .text_color(theme.foreground)
            .child(
                div()
                    .id(SharedString::from(format!("{id}-text")))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .when_some(full, |this, full| {
                        this.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                .build(window, cx)
                        })
                    })
                    .child(text),
            )
    }

    /// How many files the reviewer had covered that the comparison on screen
    /// does not have once `next` replaces it.
    fn covered_files_leaving(
        &mut self,
        next: &proofread_review::Comparison,
        cx: &mut Context<Self>,
    ) -> usize {
        self.sync_coverage(cx);
        self.review.coverage.covered_files_leaving(next)
    }

    fn render_applied(&self, applied: &Applied, cx: &mut Context<Self>) -> AnyElement {
        let mut text = applied.summary();
        // Only while coverage is shown: Off says nothing about it.
        if let Some(attention) = self.review.coverage.needing_another_look() {
            for phrase in applied.coverage_phrases(attention) {
                text.push_str(" · ");
                text.push_str(&phrase);
            }
        }
        for note in &applied.notes {
            text.push_str(" · ");
            text.push_str(note);
        }
        Self::notice_row(
            "proofread-update-summary",
            text,
            Some(applied.full()),
            false,
            cx,
        )
        .child(
            Button::new("proofread-update-clear")
                .small()
                .ghost()
                .flex_shrink_0()
                .label("Clear markers")
                .accessibility_label("Clear the changed-since-your-last-read markers")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear_update_marks(cx))),
        )
        .into_any_element()
    }

    /// One announcement in the review header: a chip that says what moved, or
    /// what a check or an update could not do. It takes room in the row, never
    /// above or below it, so nothing else on screen moves when it appears.
    fn status_chip(
        id: &'static str,
        text: String,
        full: Option<String>,
        alert: bool,
        cx: &App,
    ) -> impl gpui_kit::ParentElement + gpui_kit::IntoElement + gpui_kit::Styled + use<> {
        let theme = cx.theme();
        div()
            .id(id)
            .role(if alert { Role::Alert } else { Role::Status })
            .test_support()
            .aria_label(text.clone())
            .min_w_0()
            .flex_shrink_1()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(if alert { theme.danger } else { theme.border })
            .bg(theme.muted)
            .text_size(proofread_theme::SMALL)
            .text_color(if alert {
                theme.danger
            } else {
                theme.foreground
            })
            .child(
                div()
                    .id(SharedString::from(format!("{id}-text")))
                    .min_w_0()
                    .truncate()
                    .when_some(full, |this, full| {
                        this.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                .build(window, cx)
                        })
                    })
                    .child(text),
            )
    }

    /// What the review header says about revisions: the announcement of a
    /// newer revision, which stays until the review is updated, an update on
    /// its way or one that could not be made, and a check that could not be
    /// made.
    pub(super) fn render_revision_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let revisions = &self.review.revisions;
        if self.review.pending_update.is_some() || revisions.update == Progress::Working {
            return Some(
                Self::status_chip(
                    "proofread-revision-notice",
                    "Updating the review… what you are reading stays until the new one is ready."
                        .to_owned(),
                    None,
                    false,
                    cx,
                )
                .into_any_element(),
            );
        }
        if let Progress::Failed(message) = &revisions.update {
            return Some(
                Self::status_chip("proofread-revision-notice", message.clone(), None, true, cx)
                    .child(self.dismiss_button("Dismiss", cx))
                    .into_any_element(),
            );
        }
        if let Some(refused) = &revisions.refused {
            return Some(
                Self::status_chip("proofread-revision-notice", refused.clone(), None, true, cx)
                    .child(self.dismiss_refusal_button(cx))
                    .into_any_element(),
            );
        }
        if let Some(behind) = revisions.behind() {
            // A newer revision is a warning chip, as the boards draw it: the
            // review on screen is no longer the latest.
            let look = proofread_theme::look(cx);
            return Some(
                Self::status_chip(
                    "proofread-revision-notice",
                    behind.text(&self.opened_provider_title(cx)),
                    Some(behind.full()),
                    false,
                    cx,
                )
                .rounded_full()
                .border_color(gpui_kit::transparent_black())
                .bg(look.warning_fill)
                .text_color(look.warning_text)
                .font_medium()
                .into_any_element(),
            );
        }
        if let Progress::Failed(message) = &revisions.check {
            return Some(
                Self::status_chip(
                    "proofread-revision-check-failed",
                    message.clone(),
                    None,
                    false,
                    cx,
                )
                .child(
                    Button::new("proofread-revision-retry")
                        .small()
                        .ghost()
                        .flex_shrink_0()
                        .label("Check again")
                        .accessibility_label("Check for new revisions again")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.check_for_revisions(true, cx)
                        })),
                )
                .into_any_element(),
            );
        }
        if let Some(title) = self.revision_check_unsupported_by(cx) {
            return Some(
                Self::status_chip(
                    "proofread-revision-unsupported",
                    format!(
                        "{title} cannot say whether this pull request moved, so Proofread does \
                         not check for a newer revision. You keep reading the revisions you \
                         opened."
                    ),
                    None,
                    false,
                    cx,
                )
                .into_any_element(),
            );
        }
        if let Some(checked) = &revisions.checked {
            return Some(
                Self::status_chip(
                    "proofread-revision-checked",
                    checked.clone(),
                    None,
                    false,
                    cx,
                )
                .child(self.dismiss_button("Dismiss", cx))
                .into_any_element(),
            );
        }
        None
    }

    /// The header's command to bring the review to the newer revision. It is
    /// always there, so the row does not change shape when a revision arrives,
    /// and it says why it cannot be used when there is nothing to update to.
    pub(super) fn render_update_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let working = self.review.pending_update.is_some()
            || self.review.revisions.update == Progress::Working;
        let unavailable = if working {
            Some("The review is being updated.".to_owned())
        } else {
            commands::update_review_unavailable(self, cx)
        };
        let tip = match &unavailable {
            Some(why) => why.clone(),
            None => {
                "Replace this review with the newer revision. Your findings are kept.".to_owned()
            }
        };
        Button::new("proofread-revision-update")
            .small()
            .outline()
            .flex_shrink_0()
            .label("Update review…")
            .disabled(unavailable.is_some())
            .accessibility_label("Update review to the newer revision")
            .tooltip_with_action(
                tip,
                &crate::UpdateReview,
                Some(proofread_ui_reader::WORKSPACE_KEY_CONTEXT),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.update_review(cx)))
            .into_any_element()
    }

    fn dismiss_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("proofread-revision-dismiss")
            .small()
            .ghost()
            .flex_shrink_0()
            .label(label)
            .accessibility_label("Dismiss this message")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss_revision_notice(cx)))
    }

    fn dismiss_refusal_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("proofread-revision-dismiss")
            .small()
            .ghost()
            .flex_shrink_0()
            .label("Dismiss")
            .accessibility_label("Dismiss this message")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.review.revisions.refused = None;
                cx.notify();
            }))
    }

    /// The pull request's own pins: the base and head it is read at.
    fn forge_pins(&self, cx: &App) -> Option<(String, String)> {
        let scope = self.shown_scope(cx)?;
        Some((scope.base_revision, scope.head_revision))
    }

    /// Look where the pull request is now: one read-only request through the
    /// host, answered beside the review on screen.
    pub(super) fn check_forge_revisions(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if explicit {
            self.review.revisions.check = Progress::Working;
        }
        self.extensions
            .update(cx, |host, cx| host.check_forge_revisions(cx));
    }

    /// What the host knows about the pull request moving: the revisions it
    /// stated beside the pinned ones when it was opened, and the answer of the
    /// last look.
    pub(super) fn advance_forge_revisions(&mut self, cx: &mut Context<Self>) {
        if self.review.resume.is_some()
            || !matches!(self.active, Some(ActiveSource::Forge { .. }))
            || self.review.pending_update.is_some()
        {
            return;
        }
        let Some((base, head)) = self.forge_pins(cx) else {
            return;
        };
        let (reviews, check) = {
            let host = self.extensions.read(cx);
            (host.forge_reviews(), host.forge_revision_check())
        };
        let Some(reviews) = reviews else {
            return;
        };
        let stated = |role: &str| {
            reviews
                .reviews()
                .first()?
                .metadata()
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| {
                    (
                        revision.revision().name().to_owned(),
                        revision.revision().id().to_owned(),
                    )
                })
        };
        // The review's own words about where the pull request is now.
        let mut now: (Option<NamedId>, Option<NamedId>) =
            (stated("Current base"), stated("Current head"));
        let mut failed = None;
        match check {
            Some(RevisionCheck::Latest(latest)) => {
                now = (
                    Some((latest.base().0.to_owned(), latest.base().1.to_owned())),
                    Some((latest.head().0.to_owned(), latest.head().1.to_owned())),
                );
            }
            Some(RevisionCheck::Failed(failure)) => failed = Some(failure),
            Some(RevisionCheck::Unsupported) => {
                if std::mem::take(&mut self.review.revisions.explicit) {
                    self.review.revisions.check = Progress::Idle;
                    let title = self.opened_provider_title(cx);
                    self.review.revisions.checked = Some(format!(
                        "{title} cannot say whether the pull request moved."
                    ));
                    cx.notify();
                }
            }
            Some(RevisionCheck::Checking) | None => {}
        }
        if let Some(failure) = failed {
            let message = format!("Could not check for new revisions: {}", failure.message());
            if self.review.revisions.check != Progress::Failed(message.clone()) {
                self.review.revisions.explicit = false;
                self.review.revisions.check = Progress::Failed(message);
                cx.notify();
            }
            return;
        }
        let mut moves = Vec::new();
        for (role, pinned, now) in [("base", &base, now.0), ("head", &head, now.1)] {
            if let Some((name, id)) = now
                && &id != pinned
            {
                moves.push(Move {
                    role,
                    name,
                    from: pinned.clone(),
                    to: Some(id),
                    kind: MoveKind::Newer,
                });
            }
        }
        let latest_known = matches!(
            self.extensions.read(cx).forge_revision_check(),
            Some(RevisionCheck::Latest(_))
        );
        let behind = (!moves.is_empty()).then_some(Behind {
            origin: Origin::Forge,
            moves,
        });
        if behind.as_ref() != self.review.revisions.behind() {
            self.review.revisions.found(behind);
            cx.notify();
        }
        if latest_known {
            let explicit = std::mem::take(&mut self.review.revisions.explicit);
            if self.review.revisions.behind().is_none() && explicit {
                self.review.revisions.checked = Some(
                    "Checked just now: the pull request is where this review is pinned.".to_owned(),
                );
            }
            if self.review.revisions.check != Progress::Idle {
                self.review.revisions.check = Progress::Idle;
            }
            cx.notify();
        }
    }

    fn start_forge_update(&mut self, behind: &Behind, cx: &mut Context<Self>) {
        let Some((base, head)) = self.forge_pins(cx) else {
            return;
        };
        let moved = |role: &str, pinned: String| {
            behind
                .moves
                .iter()
                .find(|moved| moved.role == role)
                .and_then(|moved| moved.to.clone())
                .unwrap_or(pinned)
        };
        let (base, head) = (moved("base", base), moved("head", head));
        self.review.pending_update = Some(PendingUpdate::Forge);
        self.review.revisions.update = Progress::Working;
        let started = self
            .extensions
            .update(cx, |host, cx| host.update_forge_review(&base, &head, cx));
        if let Err(problem) = started {
            self.fail_update(format!("The review could not be updated: {problem}"));
        }
    }

    /// The host answered an update: apply the newer pull request, or say why
    /// it cannot be read.
    pub(super) fn advance_forge_update(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.review.pending_update, Some(PendingUpdate::Forge)) {
            return;
        }
        match self.extensions.read(cx).forge_update() {
            Some(ForgeUpdate::Ready) => self.apply_forge_update(cx),
            Some(ForgeUpdate::Failed(failure)) => {
                self.fail_update(format!(
                    "The review could not be updated: {} It is still at the revisions you were reading.",
                    failure.message()
                ));
                cx.notify();
            }
            Some(ForgeUpdate::Reading) | None => {}
        }
    }

    /// Replace the pull request on screen with the newer one, in one step.
    fn apply_forge_update(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = self.extensions.read(cx).forge_staged_reviews() else {
            return;
        };
        let Some(review) = staged.reviews().first() else {
            return;
        };
        let Some(comparison) = review.comparisons().first().cloned() else {
            return;
        };
        let revision = |role: &str| {
            review
                .metadata()
                .revisions()
                .iter()
                .find(|revision| revision.role().eq_ignore_ascii_case(role))
                .map(|revision| revision.revision().id().to_owned())
        };
        let (Some(base), Some(head)) = (revision("Base"), revision("Head")) else {
            self.fail_update(
                "The review could not be updated: the newer pull request names no base and head."
                    .to_owned(),
            );
            return;
        };
        let Some(from) = self.forge_pins(cx) else {
            return;
        };
        let (old, place) = {
            let detail = self.detail.read(cx);
            (detail.comparison().cloned(), detail.position())
        };
        let plan = {
            let place = place
                .as_ref()
                .and_then(|place| Some((place.file()?, place.path()?, place.change())));
            plan_update(old.as_ref(), place, &comparison)
        };
        let covered_left = self.covered_files_leaving(&comparison, cx);
        let against = ComparisonContext::new(&comparison, base.clone(), head.clone());
        self.review
            .findings
            .carry_forward(&comparison, &against, self.is_forge_review());
        let mut notes = plan.notes.clone();
        notes.extend(crate::findings::released_words(
            self.review.findings.released_by_update(),
        ));
        if !comparison.modes_known() {
            notes.push(
                "File modes are not known for this review, so marks were carried on paths and \
                 contents only."
                    .to_owned(),
            );
        }
        self.extensions.update(cx, |host, cx| {
            host.apply_forge_update(cx);
        });
        self.selected = Some(comparison.id().clone());
        self.review.leave_group();
        self.review.pending_update = None;
        self.review.revisions.updated(Applied {
            roles: ("base", "head"),
            from,
            to: (base, head),
            changed: plan.changed.clone(),
            left: plan.left,
            covered_left,
            notes,
        });
        let landing = plan
            .landing
            .map(|(file, path, change)| DetailPosition::restored(Some(file), Some(path), change));
        let changed = plan.changed;
        self.detail.update(cx, |detail, cx| {
            if let Some(landing) = landing {
                detail.land_next_on(landing);
            }
            detail.carry_visit_into(&comparison);
            detail.show(&comparison, cx);
            detail.set_updated_paths(changed, cx);
        });
        // The updated comparison is what the reader now holds: marks, threads
        // and the draft follow its new pins in this turn.
        self.project_destination(cx);
        self.note_review(cx);
        cx.notify();
    }
}
