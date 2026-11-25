//! The history pane's comparison list.
//!
//! Rows are selectable list items, not buttons: the pane owns a single
//! keyboard focus and Arrow/Home/End move the persistent selection, while a
//! pointer click on a row requests the same selection. A row's identity comes
//! from its comparison, never its position. A forge source's reviews appear as
//! labelled groups above their comparisons; the sample's commits appear
//! directly, as they always have.

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};
use proofread_review::ComparisonId;

use crate::identity;
use crate::review_source::{ComparisonRow, ReviewHeader, ReviewSection};

/// A request from a row to select one comparison.
type SelectHandler = Rc<dyn Fn(&ComparisonId, &mut Window, &mut App)>;

/// One row's rendered identity, labels, and selection state.
fn comparison_row(
    row: &ComparisonRow,
    selected: bool,
    on_select: SelectHandler,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let id = row.id.clone();
    div()
        .id(identity::commit_row(&row.id))
        .role(Role::ListItem)
        .test_support()
        .aria_label(row.label.clone())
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
                .child(row.title.clone()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(row.secondary.clone()),
        )
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx);
        })
        .into_any_element()
}

/// A review's identity and context, above the comparisons it offers.
fn review_header(key: &str, header: &ReviewHeader, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .id(identity::review_group(key))
        .role(Role::Group)
        .test_support()
        .aria_label(format!(
            "{} · {} — {}",
            header.id, header.title, header.context
        ))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .pt_2()
        .pb_1()
        .bg(theme.muted)
        .text_color(theme.foreground)
        .child(
            div()
                .id(identity::review_title(key))
                .test_support()
                .aria_label(header.title.clone())
                .min_w_0()
                .truncate()
                .text_xs()
                .font_medium()
                .child(header.title.clone()),
        )
        .child(
            div()
                .id(identity::review_context(key))
                .test_support()
                .aria_label(format!("{} — {}", header.id, header.context))
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{} · {}", header.id, header.context)),
        )
        .into_any_element()
}

/// The ordered comparison rows for one review source.
pub fn comparison_list(
    sections: &[ReviewSection],
    selected: Option<&ComparisonId>,
    on_select: impl Fn(&ComparisonId, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let on_select: SelectHandler = Rc::new(on_select);
    let mut rows: Vec<AnyElement> = Vec::new();
    for section in sections {
        if let Some(header) = &section.header {
            rows.push(review_header(&section.key, header, cx));
        }
        for row in &section.rows {
            rows.push(comparison_row(
                row,
                selected == Some(&row.id),
                on_select.clone(),
                cx,
            ));
        }
    }
    div()
        .id("proofread-commit-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .children(rows)
}
