//! The branch review band: a target and a feature, pinned, and how they are
//! compared.
//!
//! A branch review is one comparison of the shared reader, not a layout of its
//! own: the detail region below this band draws the same diff, file stepping,
//! and tools it draws for a commit. The band only names what is being compared
//! — both resolved revisions, the merge base, and the mode — and offers the two
//! choices a reviewer has about it. It reads a [`BranchComparison`], which no
//! Git type appears in, so another source can supply the same band.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonGroup, ButtonVariants as _},
};
use gpui_kit::{
    AnyElement, base::Selectable as _, base::StyledExt as _,
    component::scroll::ScrollableElement as _, rems,
};
use gpui_kit::{
    ClickEvent, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div,
    prelude::FluentBuilder as _,
};
use proofread_git::BranchRequest;
use proofread_review::{BranchComparison, BranchComparisonMode};

use crate::view::Proofread;
use crate::{ToggleReviewContext, WORKSPACE_KEY_CONTEXT};

/// What the workspace knows about the branch comparison it was asked for.
pub(crate) enum BranchState {
    /// The comparison is being read and prepared.
    Preparing,
    /// The comparison is on screen.
    Ready(Box<BranchComparison>),
    /// The comparison could not be read; the detail region says why.
    Failed,
}

/// The branch comparison the workspace is showing: the request it pinned and
/// where that request stands.
pub(crate) struct BranchReview {
    request: BranchRequest,
    state: BranchState,
    /// Whether the feature's own commits are shown under the band. They are
    /// within reach, not part of the default view.
    commits_open: bool,
}

impl BranchReview {
    /// A review whose comparison has been requested and not yet answered.
    pub(crate) fn preparing(request: BranchRequest) -> Self {
        Self {
            request,
            state: BranchState::Preparing,
            commits_open: false,
        }
    }

    /// Show or hide the feature's own commits.
    pub(crate) fn toggle_commits(&mut self) {
        self.commits_open = !self.commits_open;
    }

    /// Carry the disclosure over to a read of the same review.
    pub(crate) fn keep_disclosure_of(&mut self, earlier: &Self) {
        self.commits_open = earlier.commits_open;
    }

    /// The pinned request: both revisions and the mode.
    pub(crate) fn request(&self) -> &BranchRequest {
        &self.request
    }

    /// Whether the comparison is on screen or on its way, so asking for it
    /// again would change nothing.
    pub(crate) fn is_current(&self) -> bool {
        !matches!(self.state, BranchState::Failed)
    }

    pub(crate) fn ready(&mut self, review: BranchComparison) {
        self.state = BranchState::Ready(Box::new(review));
    }

    /// The comparison on screen, once it has been read.
    pub(crate) fn ready_comparison(&self) -> Option<&BranchComparison> {
        match &self.state {
            BranchState::Ready(ready) => Some(ready),
            _ => None,
        }
    }

    pub(crate) fn failed(&mut self) {
        self.state = BranchState::Failed;
    }
}

fn mode_choice(
    mode: BranchComparisonMode,
    current: BranchComparisonMode,
    cx: &mut Context<Proofread>,
) -> Button {
    let (id, name) = match mode {
        BranchComparisonMode::MergeBase => (
            "proofread-branch-mode/merge-base",
            "Compare from the merge base",
        ),
        BranchComparisonMode::TipToTip => {
            ("proofread-branch-mode/tip-to-tip", "Compare tip to tip")
        }
    };
    Button::new(id)
        .xsmall()
        .label(mode.label())
        .selected(mode == current)
        .accessibility_label(name)
        .tooltip(match mode {
            BranchComparisonMode::MergeBase => "What the feature proposes since it left the target",
            BranchComparisonMode::TipToTip => "The two tips exactly as they stand",
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_branch_mode(mode, cx)))
}

/// One labelled fact of the band, readable as a single accessible line.
///
/// `full` is the longer form hovering reveals: a revision shown by its short id
/// has its whole id there.
fn fact(
    id: &'static str,
    text: String,
    full: Option<String>,
    cx: &Context<Proofread>,
) -> AnyElement {
    div()
        .id(id)
        .when_some(full, |this, full| {
            this.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
            })
        })
        .role(Role::Label)
        .test_support()
        .flex_shrink_0()
        .aria_label(text.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// The commits the feature added, as a bounded list of their own.
///
/// Each row is a commit a reviewer can open on its own: that leaves the
/// aggregate review, which is the honest meaning of reading one commit.
fn commit_list(ready: &BranchComparison, cx: &mut Context<Proofread>) -> AnyElement {
    let theme = cx.theme();
    let mut rows = div()
        .flex()
        .flex_col()
        .max_h(rems(9.))
        .overflow_y_scrollbar();
    if ready.commits().is_empty() {
        rows = rows.child(
            div()
                .id("proofread-branch-commits-empty")
                .role(Role::Status)
                .test_support()
                .aria_label("The feature has no commits of its own.")
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("The feature has no commits of its own."),
        );
    }
    for commit in ready.commits() {
        let id = commit.id().to_owned();
        let label = format!(
            "{} · {} · {}",
            commit.short_id(),
            commit.subject(),
            commit.author()
        );
        rows = rows.child(
            div()
                .id(format!("proofread-branch-commit/{id}"))
                .role(Role::ListItem)
                .test_support()
                .aria_label(label.clone())
                .flex_shrink_0()
                .py_1()
                .px_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.foreground)
                .hover(|style| style.bg(theme.list_hover))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new("Open this commit on its own")
                        .build(window, cx)
                })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_branch_commit(&id, cx);
                })),
        );
    }
    if ready.commits_truncated() {
        rows = rows.child(
            div()
                .id("proofread-branch-commits-truncated")
                .role(Role::Status)
                .test_support()
                .aria_label("Older commits are not listed.")
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Older commits are not listed."),
        );
    }
    // The scroll owner wraps its element, so the observed list is the wrapper.
    div()
        .id("proofread-branch-commits")
        .role(Role::List)
        .test_support()
        .aria_label("Commits of the feature")
        .child(rows)
        .into_any_element()
}

/// The band above a branch comparison.
///
/// It names what is being read — both resolved revisions, the merge base and
/// the mode — in as few lines as the facts allow, because the diff below it is
/// the work. The feature's commits are one disclosure away.
pub(crate) fn render_branch_band(review: &BranchReview, cx: &mut Context<Proofread>) -> AnyElement {
    let request = review.request();
    let check = crate::view::check_button(None, cx);
    let theme = cx.theme();
    let mode = request.mode();
    let title = format!("{} into {}", request.head().name(), request.base().name());
    let (merge_base, target_line) = match &review.state {
        BranchState::Ready(ready) => (
            Some(match ready.merge_base() {
                Some(id) => format!("Merge base {}", id.chars().take(7).collect::<String>()),
                None => "No merge base: the histories share no commit".to_owned(),
            }),
            format!(
                "{} → {}",
                ready.comparison().original().label(),
                ready.comparison().modified().label()
            ),
        ),
        BranchState::Preparing => (None, format!("{} comparison…", mode.label())),
        BranchState::Failed => (None, format!("{} comparison · not available", mode.label())),
    };
    let files = match &review.state {
        BranchState::Ready(ready) => Some(match ready.comparison().files().len() {
            1 => "1 changed file".to_owned(),
            count => format!("{count} changed files"),
        }),
        _ => None,
    };
    let commit_count = match &review.state {
        BranchState::Ready(ready) => Some(ready.commits().len()),
        _ => None,
    };
    let commits_open = review.commits_open;
    // The full ids behind the short ones the band shows, whole and in one piece
    // to copy.
    let full_merge_base = match &review.state {
        BranchState::Ready(ready) => ready.merge_base().map(str::to_owned),
        _ => None,
    };
    // The full ids behind the short ones of the comparison's own line.
    let target_ids = match (&review.state, mode) {
        (BranchState::Ready(_), BranchComparisonMode::MergeBase) => Some(format!(
            "From the merge base {} to the feature tip {}",
            full_merge_base.as_deref().unwrap_or("none"),
            request.head().id()
        )),
        (BranchState::Ready(_), BranchComparisonMode::TipToTip) => Some(format!(
            "From the target tip {} to the feature tip {}",
            request.base().id(),
            request.head().id()
        )),
        _ => None,
    };
    let copyable_ids = format!(
        "Target {}: {}\nFeature {}: {}\nMerge base: {}",
        request.base().name(),
        request.base().id(),
        request.head().name(),
        request.head().id(),
        full_merge_base.as_deref().unwrap_or("none"),
    );
    div()
        .id("proofread-branch-review")
        .role(Role::Group)
        .test_support()
        .aria_label(format!("Branch review: {title}"))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .id("proofread-branch-title")
                        .role(Role::Heading)
                        .test_support()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .aria_label(title.clone())
                        .text_sm()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(title),
                )
                .child(check)
                .when_some(commit_count, |this, count| {
                    this.child(
                        Button::new("proofread-branch-commits-toggle")
                            .xsmall()
                            .ghost()
                            .flex_shrink_0()
                            .label(format!("Commits · {count}"))
                            .selected(commits_open)
                            .aria_expanded(commits_open)
                            .accessibility_label("Commits of the feature")
                            .tooltip_with_action(
                                if commits_open {
                                    "Hide the feature's commits"
                                } else {
                                    "Show the feature's commits"
                                },
                                &ToggleReviewContext,
                                Some(WORKSPACE_KEY_CONTEXT),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_review_context(cx)
                            })),
                    )
                })
                .child(
                    Button::new("proofread-branch-exit")
                        .xsmall()
                        .ghost()
                        .flex_shrink_0()
                        .label("Close")
                        .accessibility_label("Close branch review")
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.close_branch_review(cx)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x_3()
                .child(fact(
                    "proofread-branch-target",
                    format!(
                        "Target {} · {}",
                        request.base().name(),
                        request.base().short_id()
                    ),
                    Some(format!(
                        "Target {}: {}",
                        request.base().name(),
                        request.base().id()
                    )),
                    cx,
                ))
                .child(fact(
                    "proofread-branch-feature",
                    format!(
                        "Feature {} · {}",
                        request.head().name(),
                        request.head().short_id()
                    ),
                    Some(format!(
                        "Feature {}: {}",
                        request.head().name(),
                        request.head().id()
                    )),
                    cx,
                ))
                .when_some(merge_base, |this, text| {
                    this.child(fact(
                        "proofread-branch-merge-base",
                        text,
                        full_merge_base
                            .clone()
                            .map(|id| format!("Merge base: {id}")),
                        cx,
                    ))
                })
                .when_some(files, |this, text| {
                    this.child(fact("proofread-branch-files", text, None, cx))
                })
                .child(
                    Button::new("proofread-branch-copy-ids")
                        .xsmall()
                        .ghost()
                        .label("Copy ids")
                        .accessibility_label("Copy the full revision ids")
                        .tooltip("Copy the full target, feature and merge base ids")
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                copyable_ids.clone(),
                            ));
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .child(
                    div()
                        .id("proofread-comparison-target")
                        .role(Role::Label)
                        .test_support()
                        .flex_shrink(1.)
                        .min_w_0()
                        .aria_label(target_line.clone())
                        .when_some(target_ids, |this, ids| {
                            this.tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(ids.clone())
                                    .build(window, cx)
                            })
                        })
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(target_line),
                )
                .child(
                    div()
                        .id("proofread-branch-modes")
                        .role(Role::Group)
                        .test_support()
                        .aria_label("Branch comparison mode")
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().flex_shrink_0().child("Changes from"))
                        .child(
                            ButtonGroup::new("proofread-branch-mode-choices")
                                .compact()
                                .outline()
                                .child(mode_choice(BranchComparisonMode::MergeBase, mode, cx))
                                .child(mode_choice(BranchComparisonMode::TipToTip, mode, cx)),
                        ),
                ),
        )
        .when(commits_open, |this| match &review.state {
            BranchState::Ready(ready) => this.child(commit_list(ready, cx)),
            _ => this,
        })
        .into_any_element()
}
