//! Reading what a checkout has not committed.
//!
//! It is read as a commit is, from its row in the history, with no draft, marks
//! or findings: those need a revision to be pinned to, and files on disk have
//! none. What is on screen stays as it was read while the files change under
//! it. The header then says so, and **Update review…** reads them again.
//!
//! **Review changes** is what gives them a revision: the files are kept as they
//! are, staged or not, and that snapshot is reviewed against `HEAD` as two
//! branches would be. From there on it is a review like any other, with a name
//! of its own and files in the place of a branch.

use gpui_kit::component::button::ButtonGroup;
use proofread_git::{UncommittedChanges, UncommittedReview, UncommittedSide};
use proofread_ui_reader::presentation::ComparisonPresentation;

use super::*;
use crate::local_git::uncommitted::{UncommittedRequest, counts};

/// The uncommitted changes the window shows, or is reading.
pub(super) struct UncommittedView {
    id: ComparisonId,
    path: std::path::PathBuf,
    title: String,
    side: UncommittedSide,
    /// What the checkout held when the comparison on screen was read.
    read: Option<UncommittedChanges>,
    /// Why a review of them could not be started.
    refused: Option<String>,
}

/// How the changes on screen differ from what the checkout holds now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behind {
    /// The files or the index changed.
    Changed,
    /// Everything was committed or discarded.
    Gone,
}

impl Proofread {
    /// The uncommitted changes that are the selection, if they are.
    pub(super) fn shown_uncommitted(&self) -> Option<&UncommittedView> {
        self.uncommitted
            .as_ref()
            .filter(|view| self.reading_a_commit() && self.selected.as_ref() == Some(&view.id))
    }

    /// Show the changes `id` names, when a checkout has them. Returns whether
    /// `id` named any.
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

    /// Show the other side of the changes on screen.
    fn show_uncommitted_side(&mut self, side: UncommittedSide, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.uncommitted
            && view.side != side
        {
            view.side = side;
            self.read_uncommitted(cx);
        }
    }

    /// Read the side that is chosen, from the checkout as it is now.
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

    /// Why the changes on screen cannot be updated, or `None` when they can.
    pub(super) fn uncommitted_update_unavailable(&self, cx: &App) -> Option<String> {
        match self.uncommitted_behind(cx) {
            Some(Behind::Changed) => None,
            Some(Behind::Gone) => Some("Nothing is uncommitted here any more.".to_owned()),
            None => Some("These changes are up to date.".to_owned()),
        }
    }

    /// Read the changes on screen again, staying at the file and change the
    /// reviewer is at.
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

    /// Whether the review on screen is of uncommitted changes.
    pub(super) fn reviewing_uncommitted(&self) -> bool {
        self.review
            .branch
            .as_ref()
            .is_some_and(|branch| branch.of_uncommitted())
    }

    /// The checkout a review of uncommitted changes would be of: the one whose
    /// changes are on screen, or this window's.
    fn checkout_to_review(&self, cx: &App) -> Option<std::path::PathBuf> {
        let local = self.local.read(cx);
        match self.shown_uncommitted() {
            Some(view) => local
                .dirty_checkout(&view.id)
                .map(|checkout| checkout.path().to_path_buf()),
            None => local
                .checkouts()
                .iter()
                .find(|checkout| checkout.is_current() && checkout.dirty().is_some())
                .map(|checkout| checkout.path().to_path_buf()),
        }
    }

    /// Why no review of uncommitted changes can be started, or `None` when one
    /// can.
    pub(super) fn review_uncommitted_unavailable(&self, cx: &App) -> Option<String> {
        if self.local.read(cx).host().is_remote() {
            return Some("Uncommitted changes are reviewed on this machine only.".to_owned());
        }
        self.checkout_to_review(cx)
            .is_none()
            .then(|| "Nothing is uncommitted here.".to_owned())
    }

    /// Start a review of what is not committed: keep the files as they are, then
    /// open the review of them.
    pub(super) fn review_uncommitted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.checkout_to_review(cx) else {
            return;
        };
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
                // The reviewer chose something else while the files were read.
                if this.visit != visit || this.selected != asked_from {
                    cx.notify();
                    return;
                }
                match kept {
                    Ok(request) => this.open_uncommitted_review(request, window, cx),
                    Err(message) => {
                        match &mut this.uncommitted {
                            Some(view) if this.selected.as_ref() == Some(&view.id) => {
                                view.refused = Some(message);
                            }
                            _ => this.history_notice = Some(message),
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Open the review of the files `request` was kept from: the one that was
    /// started, brought up to them, when it holds work, and else a new one.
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
        // A pull request is left for the repository first, words kept.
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

    /// The header of the changes on screen: what they are, which side is shown,
    /// and whether the files have changed since.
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
                    .px(review_header::HEADER_INSET)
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
                    .px(review_header::HEADER_INSET)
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
