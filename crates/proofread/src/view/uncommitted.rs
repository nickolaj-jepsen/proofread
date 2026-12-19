use gpui_kit::component::button::ButtonGroup;
use proofread_git::{UncommittedChanges, UncommittedReview, UncommittedSide};
use proofread_ui_reader::presentation::ComparisonPresentation;
use proofread_workspace_store::SavedSubject;

use super::*;
use crate::local_git::uncommitted::{UncommittedRequest, counts};

pub(super) struct UncommittedView {
    id: ComparisonId,
    path: std::path::PathBuf,
    title: String,
    side: UncommittedSide,
    read: Option<UncommittedChanges>,
    refused: Option<String>,
}

/// The copies that the open review is read from. No Proofread deletes them
/// while they are held.
#[derive(Default)]
pub(super) struct CopiesInUse {
    ids: Vec<String>,
    held: Vec<proofread_git::CopyInUse>,
    work: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behind {
    Changed,
    Gone,
}

impl Proofread {
    /// Those of the last review are held until those of this one are.
    pub(super) fn use_copies(&mut self, cx: &mut Context<Self>) {
        let review = self.review.committed_review.as_ref();
        let ids = review
            .map(crate::device_files::copies_of)
            .unwrap_or_default();
        if ids == self.copies_in_use.ids {
            return;
        }
        let repository = review.and_then(|review| match review.subject() {
            SavedSubject::Branch(branch) => Some(branch.repository.clone()),
            SavedSubject::PullRequest(_) => None,
        });
        self.copies_in_use.ids = ids.clone();
        self.copies_in_use.work = Some(cx.spawn(async move |this, cx| {
            let hold = cx.background_spawn(async move {
                let repository = repository?;
                let hold = |id: &String| proofread_git::use_copy(&repository, id);
                Some(ids.iter().filter_map(hold).collect())
            });
            let held = hold.await.unwrap_or_default();
            this.update(cx, |this, _| this.copies_in_use.held = held)
                .ok();
        }));
    }

    pub(super) fn shown_uncommitted(&self) -> Option<&UncommittedView> {
        self.uncommitted
            .as_ref()
            .filter(|view| self.reading_a_commit() && self.selected.as_ref() == Some(&view.id))
    }

    pub(super) fn select_uncommitted(&mut self, id: &ComparisonId, cx: &mut Context<Self>) -> bool {
        let found = self.local.read(cx).dirty_checkout(id).and_then(|checkout| {
            let changes = checkout.dirty()?;
            Some(UncommittedView {
                id: id.clone(),
                path: checkout.path().to_path_buf(),
                title: checkout.title(),
                side: if changes.files(UncommittedSide::Staged) > 0 {
                    UncommittedSide::Staged
                } else {
                    UncommittedSide::Unstaged
                },
                read: None,
                refused: None,
            })
        });
        let Some(view) = found else {
            return false;
        };
        if self
            .shown_uncommitted()
            .is_some_and(|shown| shown.id == *id)
            && !self.detail.read(cx).has_failed()
        {
            return true;
        }
        self.uncommitted = Some(view);
        self.read_uncommitted(cx);
        true
    }

    fn show_uncommitted_side(&mut self, side: UncommittedSide, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.uncommitted
            && view.side != side
        {
            view.side = side;
            self.read_uncommitted(cx);
        }
    }

    pub(super) fn read_uncommitted(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &self.uncommitted else {
            return;
        };
        let request = UncommittedRequest {
            id: view.id.clone(),
            path: view.path.clone(),
            side: view.side,
        };
        self.selected = Some(request.id.clone());
        self.range_diff = None;
        self.review.leave_group();
        self.local_description = None;
        self.local_outcome = None;
        self.detail
            .update(cx, |detail, cx| detail.begin_comparison(&request.id, cx));
        let visit = self.visit;
        self.local.update(cx, |local, cx| {
            local.request_uncommitted(request, visit, cx)
        });
        self.project_destination(cx);
        cx.notify();
    }

    pub(super) fn on_uncommitted_prepared(
        &mut self,
        request: &UncommittedRequest,
        prepared: Result<(Box<UncommittedReview>, Box<ComparisonPresentation>), String>,
        cx: &mut Context<Self>,
    ) {
        if self
            .shown_uncommitted()
            .is_none_or(|view| view.id != request.id || view.side != request.side)
        {
            return;
        }
        match prepared {
            Ok((review, presentation)) => {
                let changes = review.changes().clone();
                // The side that was read may have emptied since it was chosen,
                // as when the last of it was staged: go to the one with files.
                let other = match request.side {
                    UncommittedSide::Staged => UncommittedSide::Unstaged,
                    UncommittedSide::Unstaged => UncommittedSide::Staged,
                };
                if changes.files(request.side) == 0 && changes.files(other) > 0 {
                    self.show_uncommitted_side(other, cx);
                    return;
                }
                if let Some(view) = &mut self.uncommitted {
                    view.read = Some(changes);
                    view.refused = None;
                }
                self.detail.update(cx, |detail, cx| {
                    detail.show_prepared(review.comparison(), *presentation, cx);
                    detail.end_with("End of the uncommitted changes", cx);
                });
                self.project_destination(cx);
            }
            Err(message) => self
                .detail
                .update(cx, |detail, cx| detail.show_problem(message, cx)),
        }
        cx.notify();
    }

    fn uncommitted_behind(&self, cx: &App) -> Option<Behind> {
        let view = self.shown_uncommitted()?;
        let read = view.read.as_ref()?;
        let local = self.local.read(cx);
        let checkout = local
            .checkouts()
            .iter()
            .find(|checkout| checkout.id() == &view.id)?;
        let now = checkout.changes().ok()?;
        if now.is_empty() && !read.is_empty() {
            Some(Behind::Gone)
        } else {
            (now.fingerprint() != read.fingerprint()).then_some(Behind::Changed)
        }
    }

    pub(super) fn uncommitted_update_unavailable(&self, cx: &App) -> Option<String> {
        match self.uncommitted_behind(cx) {
            Some(Behind::Changed) => None,
            Some(Behind::Gone) => Some("Nothing is uncommitted here any more.".to_owned()),
            None => Some("These changes are up to date.".to_owned()),
        }
    }

    pub(super) fn update_uncommitted(&mut self, cx: &mut Context<Self>) {
        if self.uncommitted_behind(cx) != Some(Behind::Changed) {
            return;
        }
        self.detail.update(cx, |detail, _| {
            if let Some(position) = detail.position() {
                detail.land_next_on(position);
            }
        });
        self.read_uncommitted(cx);
    }

    pub(super) fn reviewing_uncommitted(&self) -> bool {
        self.review
            .branch
            .as_ref()
            .is_some_and(|branch| branch.of_uncommitted())
    }

    /// The checkout the window's own command reviews: the one on screen, or
    /// else the one this window is in.
    fn checkout_to_review(&self, cx: &App) -> Option<ComparisonId> {
        let local = self.local.read(cx);
        match self.shown_uncommitted() {
            Some(view) => local.dirty_checkout(&view.id),
            None => local
                .checkouts()
                .iter()
                .find(|checkout| checkout.is_current() && checkout.dirty().is_some()),
        }
        .map(|checkout| checkout.id().clone())
    }

    pub(super) fn review_uncommitted_unavailable(&self, cx: &App) -> Option<String> {
        self.uncommitted_unavailable(self.checkout_to_review(cx).as_ref(), cx)
    }

    /// Why the changes of the checkout a row stands for cannot be reviewed.
    pub(super) fn uncommitted_row_unavailable(
        &self,
        id: &ComparisonId,
        cx: &App,
    ) -> Option<String> {
        self.uncommitted_unavailable(Some(id), cx)
    }

    fn uncommitted_unavailable(&self, id: Option<&ComparisonId>, cx: &App) -> Option<String> {
        let local = self.local.read(cx);
        if local.host().is_remote() {
            return Some("Uncommitted changes are reviewed on this machine only.".to_owned());
        }
        id.and_then(|id| local.dirty_checkout(id))
            .is_none()
            .then(|| "Nothing is uncommitted here.".to_owned())
    }

    pub(super) fn review_uncommitted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.checkout_to_review(cx) {
            self.review_uncommitted_of(&id, window, cx);
        }
    }

    pub(super) fn review_uncommitted_of(
        &mut self,
        id: &ComparisonId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self
            .local
            .read(cx)
            .dirty_checkout(id)
            .map(|checkout| checkout.path().to_path_buf())
        else {
            return;
        };
        let asked_of = id.clone();
        let visit = self.visit;
        let asked_from = self.selected.clone();
        self.keeping_uncommitted = Some(cx.spawn_in(window, async move |this, cx| {
            let kept = cx
                .background_spawn(async move {
                    proofread_git::snapshot_uncommitted(&path)
                        .map_err(|problem| problem.message().to_owned())
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.keeping_uncommitted = None;
                cx.notify();
                this.after_settings(window, cx, move |this, window, cx| {
                    if this.visit != visit || this.selected != asked_from {
                        return;
                    }
                    match kept {
                        Ok(request) => this.open_uncommitted_review(request, window, cx),
                        Err(message) => {
                            // Said in the header only when the header on screen
                            // is of the checkout that was asked for.
                            let shown = this
                                .shown_uncommitted()
                                .is_some_and(|view| view.id == asked_of);
                            match &mut this.uncommitted {
                                Some(view) if shown => view.refused = Some(message),
                                _ => this.history_notice = Some(message),
                            }
                            cx.notify();
                        }
                    }
                });
            })
            .ok();
        }));
        cx.notify();
    }

    fn open_uncommitted_review(
        &mut self,
        request: proofread_git::BranchRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .review
            .branch
            .as_ref()
            .is_some_and(|open| open.request().head().name() == request.head().name())
        {
            self.review.catch_up = true;
            self.continue_new_since(cx);
            return;
        }
        let repository = self
            .local
            .read(cx)
            .summary()
            .map(|summary| summary.id().as_str().to_owned());
        let started = self.reviews.known().iter().find(|known| {
            known.work
                && known.unopenable.is_none()
                && matches!(
                    known.review.subject(),
                    proofread_workspace_store::SavedSubject::Branch(saved)
                        if Some(&saved.repository) == repository.as_ref()
                            && saved.feature.name() == request.head().name()
                )
        });
        if let Some(known) = started.cloned() {
            if self.open_review(known, window, cx) {
                self.review.catch_up = true;
            }
            return;
        }
        if self.active != Some(ActiveSource::Local)
            && self.enter_repository_for_review(window, cx).is_err()
        {
            self.refocus_editor(cx);
            cx.notify();
            return;
        }
        if self.change_to_branch(request, None, window, cx).is_err() {
            self.refocus_editor(cx);
            cx.notify();
        }
    }

    pub(super) fn render_uncommitted_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.shown_uncommitted() else {
            return div().into_any_element();
        };
        let local = self.local.read(cx);
        let latest = local
            .dirty_checkout(&view.id)
            .and_then(|checkout| checkout.dirty());
        let changes = view.read.as_ref().or(latest);
        let words = changes.map(counts).unwrap_or_default();
        let files = |side| changes.map_or(0, |changes| changes.files(side));
        let (staged, unstaged) = (
            files(UncommittedSide::Staged),
            files(UncommittedSide::Unstaged),
        );
        let title = view.title.clone();
        let shown = view.side;
        let path = view.path.display().to_string();
        let behind = self.uncommitted_behind(cx);
        let totals = self.detail.read(cx).change_totals();
        let side = |side: UncommittedSide, count: usize, cx: &mut Context<Self>| {
            let (id, name, tip) = match side {
                UncommittedSide::Staged => (
                    "proofread-uncommitted-side/staged",
                    "Staged",
                    "What the next commit would hold: HEAD against the index",
                ),
                UncommittedSide::Unstaged => (
                    "proofread-uncommitted-side/unstaged",
                    "Unstaged",
                    "What is not staged, untracked files included: the index against the files on disk",
                ),
            };
            Button::new(id)
                .small()
                .label(format!("{name} ({count})"))
                .selected(shown == side)
                .aria_selected(shown == side)
                .disabled(count == 0)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.show_uncommitted_side(side, cx);
                }))
        };
        let sides = ButtonGroup::new("proofread-uncommitted-sides")
            .compact()
            .outline()
            .child(side(UncommittedSide::Staged, staged, cx))
            .child(side(UncommittedSide::Unstaged, unstaged, cx));
        let totals = totals.map(|totals| render_change_totals(totals, cx));
        let theme = cx.theme();
        let status = view.refused.clone().or_else(|| {
            behind.map(|behind| {
                match behind {
                    Behind::Changed => "The files have changed since this was read",
                    Behind::Gone => "Nothing is uncommitted here any more",
                }
                .to_owned()
            })
        });
        let refused = view.refused.is_some();
        let keeping = self.keeping_uncommitted.is_some();
        let accessible = if words.is_empty() {
            title.clone()
        } else {
            format!("{title} · {words}")
        };
        div()
            .id("proofread-uncommitted-header")
            .role(Role::Group)
            .test_support()
            .aria_label(accessible)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .px(proofread_theme::INSET)
                    .h(review_header::TITLE_ROW_HEIGHT)
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("proofread-uncommitted-title")
                            .role(Role::Heading)
                            .test_support()
                            .aria_label(title.clone())
                            .min_w_0()
                            .flex_shrink_1()
                            .truncate()
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                    .build(window, cx)
                            })
                            .text_size(proofread_theme::TITLE)
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(title),
                    )
                    .child(div().flex_1())
                    .when_some(status, |this, status| {
                        this.child(
                            div()
                                .id("proofread-uncommitted-status")
                                .role(if refused { Role::Alert } else { Role::Status })
                                .test_support()
                                .aria_label(status.clone())
                                .min_w_0()
                                .truncate()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(status),
                        )
                    })
                    .when(behind == Some(Behind::Changed), |this| {
                        this.child(
                            Button::new("proofread-uncommitted-update")
                                .small()
                                .outline()
                                .flex_shrink_0()
                                .label("Update review…")
                                .accessibility_label("Read the uncommitted changes again")
                                .tooltip_with_action(
                                    "Read the files again. You stay at the file you are at.",
                                    &crate::UpdateReview,
                                    Some(WORKSPACE_KEY_CONTEXT),
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.update_uncommitted(cx);
                                })),
                        )
                    })
                    .when(behind != Some(Behind::Gone), |this| {
                        this.child(
                            Button::new("proofread-uncommitted-review")
                                .small()
                                .outline()
                                .flex_shrink_0()
                                .label("Review changes")
                                .disabled(keeping)
                                .tooltip(
                                    "Review every uncommitted file, staged or not, as it is now",
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.review_uncommitted(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .px(proofread_theme::INSET)
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .text_size(proofread_theme::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(sides)
                    .children(totals),
            )
            .into_any_element()
    }
}
