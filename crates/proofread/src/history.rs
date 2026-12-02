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
    AnyElement, App, ClickEvent, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Role, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};
use proofread_git::HistoryEntry;
use proofread_review::ComparisonId;

use crate::clock::{self, Clock};
use crate::graph::GraphRow;
use crate::identity;
use crate::review_source::{ComparisonRow, ReviewHeader, ReviewSection};

/// The height one commit row occupies, in rems.
///
/// The virtualized list is told this height for every row, so the row itself is
/// given the same definite height: measured and declared geometry cannot drift.
/// It is the boards' 44 px row: the subject over its refs, author, age and id.
pub(crate) const ROW_HEIGHT_REMS: f32 = 44. / 12.;

/// The width one graph lane occupies, in rems.
const LANE_WIDTH_REMS: f32 = 0.8;

/// The graph line's thickness, in rems.
///
/// The resolved value never goes below one physical pixel, which is the one
/// documented pixel boundary here: a thinner line would not be drawn.
const STROKE_REMS: f32 = 0.09;

/// A request from a row to select one comparison.
pub(crate) type SelectHandler = Rc<dyn Fn(&ComparisonId, &mut Window, &mut App)>;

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
                .text_size(crate::theme::SMALL)
                .child(row.title.clone()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(crate::theme::SMALL)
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
                .text_size(crate::theme::SMALL)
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
                .text_size(crate::theme::SMALL)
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

/// A lane's line, drawn as one filled rectangle inside the graph cell.
fn stroke(left: Pixels, top: Pixels, width: Pixels, height: Pixels, color: Hsla) -> AnyElement {
    div()
        .absolute()
        .left(left)
        .top(top)
        .w(width)
        .h(height)
        .bg(color)
        .into_any_element()
}

/// How a row's place in the graph reads to assistive technology.
///
/// The cell is an image: its alternative text states the same facts the drawing
/// does — how many lanes the row has, where its node sits, how many parents it
/// has, and whether the line reaches it from above.
fn graph_label(graph: &GraphRow, entry: &HistoryEntry) -> String {
    let parents = match entry.parents().len() {
        0 => "root commit".to_owned(),
        1 => "1 parent".to_owned(),
        count => format!("{count} parents"),
    };
    let continues = if graph.joins().is_empty() {
        ""
    } else {
        " · continues"
    };
    format!(
        "Graph: lane {} of {} · {parents}{continues}",
        graph.node_lane() + 1,
        graph.lanes()
    )
}

/// The graph cell of one commit's row: its lanes, edges, and node.
///
/// The cell is drawn from the row's own topology, so a merge shows two edges
/// and a continuing line shows its lane carried in from the row above. Lane
/// geometry is rem-derived; only the hairline's minimum thickness is physical.
fn graph_cell(
    entry: &HistoryEntry,
    graph: &GraphRow,
    gutter_lanes: usize,
    theme: &gpui_kit::component::Theme,
    rem: Pixels,
) -> AnyElement {
    let lane_width = rem * LANE_WIDTH_REMS;
    let row_height = rem * ROW_HEIGHT_REMS;
    let stroke_width = (rem * STROKE_REMS).max(gpui_kit::px(1.));
    let center = row_height / 2.;
    let line = theme.muted_foreground;
    // The lane's centre line, expressed as the left edge of its own stroke.
    let lane_x = |lane: usize| lane_width * lane as f32 + (lane_width - stroke_width) / 2.;
    let mut marks: Vec<AnyElement> = Vec::new();
    for lane in graph.incoming() {
        // A line that reaches this commit's node stops at it; any other line
        // entering the row goes straight through.
        let height = if graph.joins().contains(lane) {
            center
        } else {
            row_height
        };
        marks.push(stroke(
            lane_x(*lane),
            gpui_kit::px(0.),
            stroke_width,
            height,
            line,
        ));
    }
    for lane in graph.outgoing() {
        // A parent's line starts at the node; a lane that merely continues
        // starts at the row's top edge.
        let top = if graph.parent_lanes().contains(lane) {
            center
        } else {
            gpui_kit::px(0.)
        };
        marks.push(stroke(
            lane_x(*lane),
            top,
            stroke_width,
            row_height - top,
            line,
        ));
    }
    for lane in graph
        .joins()
        .iter()
        .chain(graph.parent_lanes().iter())
        .filter(|lane| **lane != graph.node_lane())
    {
        let from = lane_x(*lane) + stroke_width / 2.;
        let to = lane_x(graph.node_lane()) + stroke_width / 2.;
        marks.push(stroke(
            from.min(to),
            center - stroke_width / 2.,
            (from - to).abs(),
            stroke_width,
            line,
        ));
    }
    let dot = lane_width * 0.5;
    marks.push(
        div()
            .absolute()
            .left(lane_x(graph.node_lane()) + (stroke_width - dot) / 2.)
            .top(center - dot / 2.)
            .size(dot)
            .rounded_full()
            .bg(theme.foreground)
            .into_any_element(),
    );
    div()
        .id(identity::graph_cell(&entry.comparison_id()))
        .role(Role::Image)
        .test_support()
        .aria_label(graph_label(graph, entry))
        .relative()
        .flex_shrink_0()
        .h(row_height)
        // The gutter is one width for the whole loaded history, so every
        // row's subject starts on the same spine whichever lanes the row uses.
        .w(lane_width * gutter_lanes.max(graph.lanes()) as f32)
        .children(marks)
        .into_any_element()
}

/// One commit of the open repository: its graph cell, refs, and metadata.
///
/// The graph is this row, not a picture beside a separate list: the lane the
/// commit sits in, the edges into and out of it, and the commit's own labels are
/// one element with one identity, so paging and re-rendering cannot separate
/// them.
pub(crate) fn commit_row(
    entry: &HistoryEntry,
    graph: &GraphRow,
    gutter_lanes: usize,
    selected: bool,
    on_select: SelectHandler,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem = window.rem_size();
    let row_height = rem * ROW_HEIGHT_REMS;
    let cell = graph_cell(entry, graph, gutter_lanes, theme, rem);
    let refs: Vec<AnyElement> = entry
        .refs()
        .iter()
        .map(|reference| {
            let display = reference.display();
            div()
                .id(identity::ref_chip(&entry.comparison_id(), reference.name()))
                .test_support()
                .aria_label(display.clone())
                .flex_shrink_0()
                .max_w(gpui_kit::rems(8.))
                .truncate()
                .px_1()
                .rounded(theme.radius * 0.5)
                .border_1()
                .border_color(theme.border)
                .text_size(crate::theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(display)
                .into_any_element()
        })
        .collect();
    let id = entry.comparison_id();
    let age = clock::relative(Clock::now(cx), entry.authored_seconds());
    let meta = format!("{} · {age} · {}", entry.author(), entry.short_oid());
    let full_date = format!("Authored {}", entry.authored_at());
    let full_id = entry.oid().to_owned();
    let hover_text = format!("{full_id}\n{full_date}");
    div()
        .id(identity::commit_row(&id))
        .role(Role::ListItem)
        .test_support()
        // The row's name carries what the line shows and what it shortens: the
        // whole id and the full date, without opening the commit.
        .aria_label(format!(
            "{} · {} · {} · {age} · commit {full_id} · {}",
            entry.short_oid(),
            entry.subject(),
            entry.author(),
            full_date.to_lowercase()
        ))
        .aria_selected(selected)
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(hover_text.clone()).build(window, cx)
        })
        .flex_shrink_0()
        // The column's width, whatever the row says: a long subject is cut to it
        // instead of making the row wider than the column that holds it.
        .w_full()
        .h(row_height)
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .border_b_1()
        .border_color(theme.border)
        .when(selected, |this| {
            this.bg(theme.list_active).text_color(theme.foreground)
        })
        .when(!selected, |this| {
            this.hover(|style| style.bg(theme.list_hover))
                .text_color(theme.foreground)
        })
        .child(cell)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(identity::row_subject(&entry.comparison_id()))
                        .test_support()
                        .aria_label(entry.subject().to_owned())
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::SMALL)
                        .child(entry.subject().to_owned()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .when(!refs.is_empty(), |this| {
                            // Names share at most half the line and each is cut
                            // to its own width, so they never push the author,
                            // age and id off the row.
                            this.child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .min_w_0()
                                    .max_w_1_2()
                                    .overflow_hidden()
                                    .children(refs),
                            )
                        })
                        .child(
                            div()
                                .id(identity::row_meta(&entry.comparison_id()))
                                .test_support()
                                .aria_label(meta.clone())
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(meta),
                        ),
                ),
        )
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx);
        })
        .into_any_element()
}
