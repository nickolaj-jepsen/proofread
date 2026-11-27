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
use gpui_kit::{AnyElement, base::Selectable as _, base::StyledExt as _};
use gpui_kit::{
    ClickEvent, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div,
    prelude::FluentBuilder as _,
};
use proofread_git::BranchRequest;
use proofread_review::{BranchComparison, BranchComparisonMode};

use crate::view::Proofread;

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
}

impl BranchReview {
    /// A review whose comparison has been requested and not yet answered.
    pub(crate) fn preparing(request: BranchRequest) -> Self {
        Self {
            request,
            state: BranchState::Preparing,
        }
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
fn fact(id: &'static str, text: String, cx: &Context<Proofread>) -> AnyElement {
    div()
        .id(id)
        .role(Role::Label)
        .test_support()
        .flex_shrink_0()
        .aria_label(text.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// The band above a branch comparison.
pub(crate) fn render_branch_band(review: &BranchReview, cx: &mut Context<Proofread>) -> AnyElement {
    let request = review.request();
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
        .py_2()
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
                    cx,
                ))
                .child(fact(
                    "proofread-branch-feature",
                    format!(
                        "Feature {} · {}",
                        request.head().name(),
                        request.head().short_id()
                    ),
                    cx,
                ))
                .when_some(merge_base, |this, text| {
                    this.child(fact("proofread-branch-merge-base", text, cx))
                })
                .when_some(files, |this, text| {
                    this.child(fact("proofread-branch-files", text, cx))
                }),
        )
        .child(
            div()
                .id("proofread-comparison-target")
                .role(Role::Label)
                .test_support()
                .flex_shrink_0()
                .aria_label(target_line.clone())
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
                .child(div().flex_shrink_0().child("Compare"))
                .child(
                    ButtonGroup::new("proofread-branch-mode-choices")
                        .compact()
                        .outline()
                        .child(mode_choice(BranchComparisonMode::MergeBase, mode, cx))
                        .child(mode_choice(BranchComparisonMode::TipToTip, mode, cx)),
                ),
        )
        .into_any_element()
}
