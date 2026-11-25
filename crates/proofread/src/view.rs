//! The production Proofread window view.

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName,
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};

use crate::APP_NAME;

/// The initial workspace state: no repository has been opened in this build.
const NO_REPOSITORY_TITLE: &str = "No repository open";
const NO_REPOSITORY_DESCRIPTION: &str = "Proofread reviews local Git history and changes. Repository browsing is not available in this build.";

/// The application's root view.
///
/// It currently renders the title band and the initial workspace state; Git
/// browsing and plugin contributions arrive in later milestones.
pub struct Proofread;

impl Proofread {
    /// Create the root view.
    pub fn new() -> Self {
        Self
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("proofread-titlebar")
            .test_support()
            .flex_shrink_0()
            .h_10()
            .px_4()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("proofread-title")
                    .role(Role::Heading)
                    .test_support()
                    .aria_label(APP_NAME)
                    .text_sm()
                    .font_semibold()
                    .child(APP_NAME),
            )
    }

    fn render_initial_state(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("proofread-initial-state")
            .role(Role::Group)
            .test_support()
            .aria_label(NO_REPOSITORY_TITLE)
            .flex_1()
            .min_h_0()
            .p_3()
            .child(
                Empty::new().header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(IconName::FolderOpen)),
                        )
                        .title(EmptyTitle::new().child(NO_REPOSITORY_TITLE))
                        .description(EmptyDescription::new().child(NO_REPOSITORY_DESCRIPTION)),
                ),
            )
    }
}

impl Default for Proofread {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for Proofread {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_title_bar(cx))
            .child(self.render_initial_state(cx))
    }
}
