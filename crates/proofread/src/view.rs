//! The production Proofread window view.
//!
//! The window is a compact review workspace: a chrome band naming the current
//! context, and the two regions the review task is built from — a subordinate
//! history pane and a detail pane that receives the surplus width.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    resizable::{ResizableState, h_resizable, resizable_panel},
    scroll::ScrollableElement as _,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Role, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div,
};

use crate::{APP_NAME, DETAIL_MIN_WIDTH, HISTORY_INITIAL_WIDTH, HISTORY_MIN_WIDTH};

/// The workspace context shown while no repository is open.
const NO_REPOSITORY: &str = "No repository";

const HISTORY_PANE_TITLE: &str = "History";
const HISTORY_EMPTY_TITLE: &str = "No commits yet";
const HISTORY_EMPTY_DESCRIPTION: &str = "Commit history appears here once a repository is open.";

const DETAIL_PANE_TITLE: &str = "Details";
const DETAIL_EMPTY_TITLE: &str = "No commit selected";
const DETAIL_EMPTY_DESCRIPTION: &str =
    "Select a commit in History to review its message and changes.";

/// The application's root view.
///
/// It owns the review workspace's presentation: the chrome band and the two
/// panes, each with its own overflow. Git data arrives in later milestones;
/// until then both panes state what is missing instead of offering commands
/// that cannot work yet.
pub struct Proofread {
    /// The retained divider position and pane sizes of the workspace split.
    split: Entity<ResizableState>,
    /// Keyboard ownership of the history pane.
    history_focus: FocusHandle,
    /// Keyboard ownership of the detail pane.
    detail_focus: FocusHandle,
}

impl Proofread {
    /// Create the root view and give the workspace an explicit keyboard owner.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history_focus = cx.focus_handle().tab_stop(true);
        let detail_focus = cx.focus_handle().tab_stop(true);
        // Reviewing starts in the history list; the focus must be owned
        // explicitly rather than left to whichever control happens to exist.
        history_focus.focus(window, cx);
        Self {
            split: cx.new(|_| ResizableState::default()),
            history_focus,
            detail_focus,
        }
    }

    fn render_chrome(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("proofread-titlebar")
            .test_support()
            .flex_shrink_0()
            .h_10()
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .font_family(theme.font_family.clone())
            .child(
                div()
                    .id("proofread-title")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(APP_NAME)
                    .text_sm()
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child(APP_NAME),
            )
            .child(
                div()
                    .id("proofread-context")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(NO_REPOSITORY)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(NO_REPOSITORY),
            )
    }

    fn render_workspace(&self, window: &Window, cx: &App) -> impl IntoElement {
        // Pane geometry is expressed in rems so it follows the application's
        // base font; the split itself owns clamping and distribution.
        let rem = window.rem_size();
        div()
            .id("proofread-workspace")
            .test_support()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                h_resizable("proofread-split")
                    .with_state(&self.split)
                    .child(
                        resizable_panel()
                            .size(HISTORY_INITIAL_WIDTH.to_pixels(rem))
                            .size_range(HISTORY_MIN_WIDTH.to_pixels(rem)..Pixels::MAX)
                            .child(render_pane(
                                PaneSpec {
                                    pane_id: "proofread-history-pane",
                                    header_id: "proofread-history-header",
                                    body_id: "proofread-history-body",
                                    empty_id: "proofread-history-empty",
                                    title: HISTORY_PANE_TITLE,
                                    icon: IconName::GitGraph,
                                    empty_title: HISTORY_EMPTY_TITLE,
                                    empty_description: HISTORY_EMPTY_DESCRIPTION,
                                    focus: &self.history_focus,
                                },
                                cx,
                            )),
                    )
                    .child(
                        resizable_panel()
                            .size_range(DETAIL_MIN_WIDTH.to_pixels(rem)..Pixels::MAX)
                            .child(render_pane(
                                PaneSpec {
                                    pane_id: "proofread-detail-pane",
                                    header_id: "proofread-detail-header",
                                    body_id: "proofread-detail-body",
                                    empty_id: "proofread-detail-empty",
                                    title: DETAIL_PANE_TITLE,
                                    icon: IconName::GitCommitHorizontal,
                                    empty_title: DETAIL_EMPTY_TITLE,
                                    empty_description: DETAIL_EMPTY_DESCRIPTION,
                                    focus: &self.detail_focus,
                                },
                                cx,
                            )),
                    ),
            )
    }
}

impl Render for Proofread {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_chrome(cx))
            .child(self.render_workspace(window, cx))
    }
}

/// The identity, labels, and empty state of one workspace pane.
struct PaneSpec<'a> {
    pane_id: &'static str,
    header_id: &'static str,
    body_id: &'static str,
    empty_id: &'static str,
    title: &'static str,
    icon: IconName,
    empty_title: &'static str,
    empty_description: &'static str,
    /// The focus handle this pane owns as a tab stop.
    focus: &'a FocusHandle,
}

/// One pane: a heading band and a body that owns its own overflow.
fn render_pane(spec: PaneSpec<'_>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id(spec.pane_id)
        .role(Role::Region)
        .test_support()
        .track_focus(spec.focus)
        .tab_stop(true)
        .aria_label(spec.title)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id(spec.header_id)
                .role(Role::Heading)
                .test_support()
                .aria_label(spec.title)
                .flex()
                .flex_shrink_0()
                .items_center()
                .h_8()
                .px_3()
                .border_b_1()
                .border_color(theme.border)
                // The pane owns the focus; its heading band shows it. A tint
                // and an accented underline need no inset, so focusing never
                // shifts the pane's content and the ring cannot be clipped by
                // the neighbouring pane.
                .in_focus(|style| style.bg(theme.muted).border_color(theme.ring))
                .font_family(theme.font_family.clone())
                .text_sm()
                .font_medium()
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().child(spec.title)),
        )
        .child(
            div()
                .id(spec.body_id)
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .id(spec.empty_id)
                        .role(Role::Group)
                        .test_support()
                        .aria_label(spec.empty_title)
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            Empty::new().header(
                                EmptyHeader::new()
                                    .media(
                                        EmptyMedia::new()
                                            .with_variant(EmptyMediaVariant::Icon)
                                            .child(Icon::new(spec.icon)),
                                    )
                                    .title(EmptyTitle::new().child(spec.empty_title))
                                    .description(
                                        EmptyDescription::new().child(spec.empty_description),
                                    ),
                            ),
                        ),
                ),
        )
}
