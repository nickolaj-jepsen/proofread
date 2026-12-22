use std::time::Duration;

use gpui_kit::SharedString;

use proofread_comparison::{BranchComparison, PinnedRevision};
use proofread_extensions::{ForgeUpdate, RevisionCheck};
use proofread_git::{BranchRequest, TipMove};
use proofread_preferences::CHECK_PULL_REQUESTS;
use proofread_workspace_store::SavedSince;

use super::revision_read::{RevisionRead, ShowRead};
use super::*;
use crate::local_git::LocalGitEvent;
use crate::revisions::{Applied, Behind, Move, MoveKind, Origin, Progress, UNCOMMITTED_ROLES};
use proofread_ui_reader::presentation::ComparisonPresentation;

pub(crate) const LOCAL_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// How many local intervals pass between looks at a pull request. A pull
/// request is a request to the forge, so it is asked about far less often: one
/// GET per minute while it is on screen.
pub(crate) const FORGE_CHECK_EVERY: u32 = 12;

type NamedId = (String, String);

pub(crate) enum PendingUpdate {
    Branch {
        request: BranchRequest,
        from: (String, String),
        since: Option<Box<SavedSince>>,
    },
    Forge,
}

impl Proofread {
    pub(super) fn on_revision_tick(&mut self, cx: &mut Context<Self>) {
        self.revision_ticks = self.revision_ticks.wrapping_add(1);
        if self.reading_a_commit() {
            self.local
                .update(cx, |local, cx| local.tick_uncommitted(cx));
        }
        if self
            .revision_ticks
            .is_multiple_of(super::notices::REQUESTS_EVERY)
        {
            self.ask_for_requests(cx);
        }
        let minute = self.revision_ticks.is_multiple_of(FORGE_CHECK_EVERY);
        if self.review.branch.is_some() || minute {
            self.check_unasked(cx);
        }
        if self.review.branch.is_some() && minute {
            // A check that finds nothing new draws nothing, and ages on screen
            // ("2 minutes ago") have to go on counting.
            cx.notify();
        }
    }

    /// A check nobody asked for, which the reviewer can turn off for a pull
    /// request: it is a request to the forge.
    pub(super) fn check_unasked(&mut self, cx: &mut Context<Self>) {
        if self.review.branch.is_some() || self.preferences.read(cx).get(&CHECK_PULL_REQUESTS) {
            self.check_for_revisions(false, cx);
        }
    }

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

    pub(crate) fn check_for_revisions(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if !self.reviewing_a_moving_source(cx) || self.review.pending_update.is_some() {
            return;
        }
        let before = self.review.revisions.shown();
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
        if explicit || self.review.revisions.shown() != before {
            cx.notify();
        }
    }

    pub(super) fn on_tips_checked(
        &mut self,
        base: &PinnedRevision,
        head: &PinnedRevision,
        result: Result<proofread_git::BranchTips, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(branch) = &self.review.branch else {
            return;
        };
        if branch.request().base() != base || branch.request().head() != head {
            return;
        }
        if self.review.pending_update.is_some() {
            return;
        }
        let uncommitted = branch.of_uncommitted();
        let before = self.review.revisions.shown();
        let explicit = std::mem::take(&mut self.review.revisions.explicit);
        let catch_up = std::mem::take(&mut self.review.catch_up);
        let asked = explicit || catch_up || self.review.new_since;
        let tips = match result {
            Ok(tips) => tips,
            Err(problem) => {
                self.review.revisions.check =
                    Progress::Failed(format!("Could not check for new revisions: {problem}"));
                if asked || self.review.revisions.shown() != before {
                    cx.notify();
                }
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
                self.review.revisions.checked = Some(if uncommitted {
                    "Checked just now: the files are as this review read them.".to_owned()
                } else {
                    "Checked just now: the branches are where this review is pinned.".to_owned()
                });
            }
        } else {
            self.review.revisions.found(Some(Behind {
                origin: if uncommitted {
                    Origin::Uncommitted
                } else {
                    Origin::Local
                },
                moves,
            }));
        }
        self.tell_of_revision(cx);
        if catch_up
            && self
                .review
                .revisions
                .behind()
                .is_some_and(Behind::is_updatable)
        {
            self.update_review(cx);
        }
        if self.review.new_since {
            if self.review.revisions.behind().is_some() {
                self.update_review(cx);
            } else {
                self.show_part(true, None, cx);
            }
            self.review.new_since = false;
        }
        if asked || self.review.revisions.shown() != before {
            cx.notify();
        }
    }

    pub(super) fn continue_new_since(&mut self, cx: &mut Context<Self>) {
        if (self.review.new_since || self.review.catch_up) && self.reviewing_a_moving_source(cx) {
            self.check_for_revisions(false, cx);
        }
    }

    pub(super) fn dismiss_revision_notice(&mut self, cx: &mut Context<Self>) {
        self.review.revisions.checked = None;
        if matches!(self.review.revisions.update, Progress::Failed(_)) {
            self.review.revisions.update = Progress::Idle;
        }
        cx.notify();
    }

    pub(super) fn clear_update_marks(&mut self, cx: &mut Context<Self>) {
        self.review.revisions.applied = None;
        self.detail.update(cx, |detail, cx| {
            detail.set_updated_paths(Default::default(), cx)
        });
        self.note_review(cx);
        cx.notify();
    }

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

    pub(super) fn update_review(&mut self, cx: &mut Context<Self>) {
        if self.shown_uncommitted().is_some() {
            self.update_uncommitted(cx);
            return;
        }
        let Some(behind) = self.review.revisions.behind().cloned() else {
            self.review.revisions.refused =
                Some("This review is up to date: there is nothing to update to.".to_owned());
            cx.notify();
            return;
        };
        if !behind.is_updatable() {
            self.review.revisions.refused = Some(match behind.origin {
                Origin::Uncommitted => behind.text(""),
                _ => "A branch of this review was deleted, so there is nothing to update to."
                    .to_owned(),
            });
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
            Origin::Local | Origin::Uncommitted => self.start_local_update(&behind, cx),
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
        let shown = self.review.new_since || branch.shows_since();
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

    pub(super) fn fail_update(&mut self, message: String) {
        self.review.pending_update = None;
        self.review.revisions.update = Progress::Failed(message);
    }

    pub(super) fn cancel_update(&mut self) {
        if self.review.pending_update.take().is_some() {
            self.review.revisions.update = Progress::Idle;
        }
    }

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
        let earlier = self
            .review
            .branch
            .as_ref()
            .and_then(|branch| branch.own_comparison())
            .map(|own| own.comparison().clone());

        // The commits shown stay on screen while the updated review has them.
        let commits = self
            .review
            .branch
            .as_ref()
            .and_then(|branch| branch.commits())
            .filter(|commits| {
                [&commits.oldest, &commits.newest]
                    .into_iter()
                    .all(|id| review.commits().iter().any(|held| held.id() == id))
            })
            .cloned();
        let mut next = BranchReview::preparing(request.clone(), since).with_commits(commits);
        let scoped = next.scoped();
        if scoped {
            next.keep_own(review);
        } else {
            next.ready(review);
        }
        let shown_id = next.shown_request().comparison_id();
        let show = if scoped {
            ShowRead::Scope(shown_id)
        } else {
            ShowRead::Prepared(presentation)
        };
        self.apply_revision_read(
            RevisionRead {
                earlier,
                comparison,
                roles: if next.of_uncommitted() {
                    UNCOMMITTED_ROLES
                } else {
                    ("target", "feature")
                },
                from,
                to: (
                    request.base().id().to_owned(),
                    request.head().id().to_owned(),
                ),
                notes: Vec::new(),
                show,
            },
            |this, _| this.review.branch = Some(next),
            cx,
        );
    }

    pub(super) fn revision_check_unsupported_by(&self, cx: &App) -> Option<String> {
        self.opened_provider(cx)
            .filter(|entry| !entry.supports(proofread_extensions::ForgeCapability::Revisions))
            .map(|entry| entry.title().to_owned())
    }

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
            .px(proofread_theme::INSET)
            .py_0p5()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.group_box)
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

    pub(super) fn covered_files_leaving(
        &mut self,
        next: &proofread_review::Comparison,
        cx: &mut Context<Self>,
    ) -> usize {
        self.sync_coverage(cx);
        self.review.coverage.covered_files_leaving(next)
    }

    fn render_applied(&self, applied: &Applied, cx: &mut Context<Self>) -> AnyElement {
        let mut text = applied.summary();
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
            .bg(theme.group_box)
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

    pub(super) fn render_update_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let working = self.review.pending_update.is_some()
            || self.review.revisions.update == Progress::Working;
        if !working && commands::update_review_unavailable(self, cx).is_some() {
            return None;
        }
        let tip = if working {
            "The review is being updated."
        } else {
            "Replace this review with the newer revision. Your findings are kept."
        };
        let button = Button::new("proofread-revision-update")
            .small()
            .outline()
            .flex_shrink_0()
            .label("Update review…")
            .disabled(working)
            .accessibility_label("Update review to the newer revision")
            .tooltip_with_action(
                tip,
                &crate::UpdateReview,
                Some(proofread_ui_reader::WORKSPACE_KEY_CONTEXT),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.update_review(cx)));
        Some(button.into_any_element())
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

    fn forge_pins(&self, cx: &App) -> Option<(String, String)> {
        let scope = self.shown_scope(cx)?;
        Some((scope.base_revision, scope.head_revision))
    }

    pub(super) fn check_forge_revisions(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if explicit {
            self.review.revisions.check = Progress::Working;
        }
        self.extensions
            .update(cx, |host, cx| host.check_forge_revisions(cx));
    }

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
            self.tell_of_revision(cx);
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
        let earlier = self.detail.read(cx).comparison().cloned();
        let mut notes = Vec::new();
        if !comparison.modes_known() {
            notes.push(
                "File modes are not known for this review, so marks were carried on paths and \
                 contents only."
                    .to_owned(),
            );
        }
        self.apply_revision_read(
            RevisionRead {
                earlier,
                comparison,
                roles: ("base", "head"),
                from,
                to: (base, head),
                notes,
                show: ShowRead::Staged,
            },
            // Counting departing marks can save the old place in the review
            // index. Keep its old pins until that work is done.
            |this, cx| {
                this.extensions.update(cx, |host, cx| {
                    host.apply_forge_update(cx);
                });
                this.review.leave_group();
            },
            cx,
        );
    }
}
