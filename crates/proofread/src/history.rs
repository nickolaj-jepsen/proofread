//! The history pane's sample commit list.
//!
//! Rows are selectable list items, not buttons: the pane owns a single
//! keyboard focus and Arrow/Home/End move the persistent selection, while a
//! pointer click on a row requests the same selection. A row's identity comes
//! from its comparison, never its position.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};
use proofread_review::ComparisonId;
use proofread_sample::{SampleCommit, SampleReview};

use crate::identity;

/// A request from a row to select one comparison.
type SelectHandler = Rc<dyn Fn(&ComparisonId, &mut Window, &mut App)>;

/// One row's rendered identity, label, and selection state.
fn commit_row(
    commit: &SampleCommit,
    selected: bool,
    on_select: SelectHandler,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let metadata = commit.metadata();
    let id = commit.comparison().id().clone();
    let label = format!("{} · {}", metadata.short_id(), metadata.subject());
    let row_id = identity::commit_row(&id);
    div()
        .id(row_id)
        .role(Role::ListItem)
        .test_support()
        .aria_label(label)
        .aria_selected(selected)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(theme.border)
        .when(selected, |this| {
            this.bg(theme.list_active).text_color(theme.foreground)
        })
        .when(!selected, |this| {
            this.hover(|style| style.bg(theme.list_hover))
                .text_color(theme.foreground)
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .child(metadata.subject().to_owned()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(metadata.short_id().to_owned())
                .child(metadata.author().to_owned()),
        )
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx);
        })
}

/// The ordered commit rows for one review source.
pub fn commit_list(
    review: &SampleReview,
    selected: Option<&ComparisonId>,
    on_select: impl Fn(&ComparisonId, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let on_select: SelectHandler = Rc::new(on_select);
    div()
        .id("proofread-commit-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .children(review.commits().iter().map(|commit| {
            commit_row(
                commit,
                selected == Some(commit.comparison().id()),
                on_select.clone(),
                cx,
            )
        }))
}
