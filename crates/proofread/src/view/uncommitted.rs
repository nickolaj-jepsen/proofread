//! Reading what a checkout has not committed.
//!
//! It is read as a commit is, from its row in the history, with no draft, marks
//! or findings: those need a revision to be pinned to, and files on disk have
//! none. What is on screen stays as it was read while the files change under
//! it. The header then says so, and **Update review…** reads them again.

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
        let status = behind.map(|behind| match behind {
            Behind::Changed => "The files have changed since this was read",
            Behind::Gone => "Nothing is uncommitted here any more",
        });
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
                                .role(Role::Status)
                                .test_support()
                                .aria_label(status)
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
