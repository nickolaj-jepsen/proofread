use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, Point, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, canvas, div, point,
    prelude::FluentBuilder as _, px, quad, relative, rems, size,
};
use proofread_comparison::ComparisonId;
use proofread_git::{CommitRef, HistoryEntry, RefKind};
use proofread_theme::Look;

use crate::graph::{GraphRow, ref_colour};
use crate::identity;

/// The virtualized list is told this height for every row, so the row itself is
/// given the same definite height: measured and declared geometry cannot drift.
pub const ROW_HEIGHT_REMS: f32 = proofread_theme::at_base(50.).0;

const LANE_WIDTH_REMS: f32 = proofread_theme::at_base(14.).0;

const STROKE_REMS: f32 = proofread_theme::at_base(2.).0;

const REFS_SHARE: f32 = 0.72;

const META_MIN_REMS: f32 = proofread_theme::at_base(104.).0;

const DOT_REMS: f32 = proofread_theme::at_base(9.).0;

pub type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

pub type RevealHandler = Rc<dyn Fn(&str, &mut App)>;

#[derive(Clone)]
pub struct RowMenus {
    pub row: MenuBuilder,
    pub reveal: RevealHandler,
    pub hover: Rc<dyn Fn(&mut App)>,
    /// A focus handle the *selected* row holds, so the window can put the
    /// keyboard inside it and open the row's menu as Shift+F10 does there.
    pub keyboard: Option<FocusHandle>,
}

#[derive(Clone, Copy)]
pub struct RowHints<'a> {
    /// A popup is open: no tooltip is drawn, because the Kit draws tooltips
    /// above popups and would cover the menu's first items.
    pub quiet: bool,
    pub column: Pixels,
    /// How many files the commit changed, once that has been read.
    pub files: Option<usize>,
    pub sought: Sought<'a>,
}

/// How a row stands in a search of the history it is listed in.
#[derive(Clone, Copy, Default)]
pub enum Sought<'a> {
    /// Nothing is searched for, or the search has not come to the row.
    #[default]
    Unasked,
    /// The search passed the row by. Its words are drawn faint and its graph
    /// as ever, so the lanes between the commits found stay whole.
    Passed,
    Found {
        /// Where the subject holds what was searched for.
        subject: &'a [std::ops::Range<usize>],
        /// How many lines the commit adds or removes that hold it.
        lines: usize,
    },
}

impl Sought<'_> {
    fn is_passed(self) -> bool {
        matches!(self, Self::Passed)
    }
}

/// How strong the words of a row are that a search passed by.
const PASSED_OPACITY: f32 = 0.4;

/// What a row found by a search adds to its accessible name: the faint rows
/// around it say nothing to a reader who does not see them.
pub const FOUND_LABEL: &str = "matches the search";

/// `text` with the parts a search found in it marked.
pub fn marked(text: &str, found: &[std::ops::Range<usize>], colour: Hsla) -> gpui_kit::StyledText {
    let style = gpui_kit::HighlightStyle {
        color: Some(colour),
        font_weight: Some(gpui_kit::FontWeight::SEMIBOLD),
        ..Default::default()
    };
    gpui_kit::StyledText::new(text.to_owned())
        .with_highlights(found.iter().map(|range| (range.clone(), style)))
}

pub type SelectHandler = Rc<dyn Fn(&ComparisonId, &mut Window, &mut App)>;

#[derive(Clone)]
pub struct RowSelection {
    pub selected: bool,
    pub in_range: bool,
    pub menu_target: bool,
    pub previewed: bool,
    pub list_has_keyboard: bool,
    pub pulse: bool,
    pub on_select: SelectHandler,
    pub on_extend: SelectHandler,
}

pub const PULSE: std::time::Duration = std::time::Duration::from_millis(600);

fn reveal_pulse(ring: Hsla, id: &ComparisonId, reduce_motion: bool) -> AnyElement {
    let tint = div()
        .id(format!("proofread-reveal-pulse/{}", id.as_str()))
        .test_support()
        .absolute()
        .inset_0()
        .bg(ring.opacity(0.2));
    if reduce_motion {
        return tint.into_any_element();
    }
    gpui_kit::base::animation::EffectTransition::new(PULSE)
        .fade(1., 0.)
        .apply(tint, format!("proofread-reveal-pulse-fade/{}", id.as_str()))
        .into_any_element()
}

pub struct ReviewHeader {
    id: String,
    title: String,
    context: String,
}

impl ReviewHeader {
    pub fn new(id: String, title: String, context: String) -> Self {
        Self { id, title, context }
    }
}

pub struct ComparisonRow {
    id: ComparisonId,
    label: String,
    title: String,
    secondary: String,
}

impl ComparisonRow {
    pub fn new(id: ComparisonId, label: String, title: String, secondary: String) -> Self {
        Self {
            id,
            label,
            title,
            secondary,
        }
    }

    pub fn id(&self) -> &ComparisonId {
        &self.id
    }
}

pub struct ReviewSection {
    key: String,
    header: Option<ReviewHeader>,
    rows: Vec<ComparisonRow>,
}

impl ReviewSection {
    pub fn new(key: String, header: Option<ReviewHeader>, rows: Vec<ComparisonRow>) -> Self {
        Self { key, header, rows }
    }

    pub fn rows(&self) -> &[ComparisonRow] {
        &self.rows
    }
}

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
        .px(proofread_theme::INSET)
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
                .text_size(proofread_theme::SMALL)
                .child(row.title.clone()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(row.secondary.clone()),
        )
        .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_select(&id, window, cx);
        })
        .into_any_element()
}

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
        .px(proofread_theme::INSET)
        .pt_2()
        .pb_1()
        .bg(theme.group_box)
        .text_color(theme.foreground)
        .child(
            div()
                .id(identity::review_title(key))
                .test_support()
                .aria_label(header.title.clone())
                .min_w_0()
                .truncate()
                .text_size(proofread_theme::SMALL)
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
                .text_size(proofread_theme::SMALL)
                .text_color(theme.muted_foreground)
                .child(format!("{} · {}", header.id, header.context)),
        )
        .into_any_element()
}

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

fn graph_label(graph: &GraphRow, parents: usize) -> String {
    let parents = match parents {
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

struct GraphPaint {
    graph: GraphRow,
    look: Look,
    lane_width: Pixels,
    stroke: Pixels,
    dot: Pixels,
    checked_out: bool,
    uncommitted: bool,
}

impl GraphPaint {
    fn stroke(
        &self,
        from: Point<Pixels>,
        ctrl: Option<Point<Pixels>>,
        to: Point<Pixels>,
        colour: Hsla,
        window: &mut Window,
    ) {
        let mut path = PathBuilder::stroke(self.stroke);
        path.move_to(from);
        match ctrl {
            Some(ctrl) => path.curve_to(to, ctrl),
            None => path.line_to(to),
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, colour);
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let graph = &self.graph;
        let x = |lane: usize| bounds.left() + self.lane_width * (lane as f32 + 0.5);
        let (top, bottom) = (bounds.top(), bounds.bottom());
        let center = bounds.center().y;
        let node = graph.node_lane();
        let radius = self.dot / 2.;
        let node_x = x(node);
        let at_ring = |lane: usize| {
            if lane > node {
                node_x + radius
            } else {
                node_x - radius
            }
        };
        for &lane in graph.incoming() {
            let colour = self.look.lane(graph.colour_in(lane));
            if !graph.joins().contains(&lane) {
                self.stroke(
                    point(x(lane), top),
                    None,
                    point(x(lane), bottom),
                    colour,
                    window,
                );
            } else if lane == node {
                self.stroke(
                    point(node_x, top),
                    None,
                    point(node_x, center - radius),
                    colour,
                    window,
                );
            } else {
                self.stroke(
                    point(x(lane), top),
                    Some(point(x(lane), center)),
                    point(at_ring(lane), center),
                    self.look.lane(graph.colour_in(lane)),
                    window,
                );
            }
        }
        let mut drawn: Vec<usize> = Vec::new();
        for &lane in graph.parent_lanes() {
            if drawn.contains(&lane) {
                continue;
            }
            drawn.push(lane);
            if lane == node {
                self.stroke(
                    point(node_x, center + radius),
                    None,
                    point(node_x, bottom),
                    self.look.lane(graph.node_colour()),
                    window,
                );
            } else {
                self.stroke(
                    point(at_ring(lane), center),
                    Some(point(x(lane), center)),
                    point(x(lane), bottom),
                    self.look.lane(graph.colour_out(lane.max(node))),
                    window,
                );
            }
        }
        let colour = self.look.lane(graph.node_colour());
        let ring = Bounds::centered_at(point(node_x, center), size(self.dot, self.dot));
        window.paint_quad(quad(
            ring,
            radius,
            if self.checked_out {
                colour
            } else {
                gpui_kit::transparent_black()
            },
            self.stroke,
            colour,
            if self.uncommitted {
                BorderStyle::Dashed
            } else {
                BorderStyle::Solid
            },
        ));
    }
}

#[derive(Clone, Copy)]
enum Node {
    Commit { parents: usize, filled: bool },
    Uncommitted,
}

fn graph_cell(
    id: &ComparisonId,
    graph: &GraphRow,
    gutter_lanes: usize,
    node: Node,
    cx: &App,
    rem: Pixels,
) -> AnyElement {
    let lane_width = rem * LANE_WIDTH_REMS;
    let paint = GraphPaint {
        graph: graph.clone(),
        look: proofread_theme::look(cx),
        lane_width,
        stroke: (rem * STROKE_REMS).max(px(1.)), // house-lint: allow raw-px a one-pixel stroke floor for the graph
        dot: rem * DOT_REMS,
        checked_out: matches!(node, Node::Commit { filled: true, .. }),
        uncommitted: matches!(node, Node::Uncommitted),
    };
    let label = match node {
        Node::Commit { parents, .. } => graph_label(graph, parents),
        Node::Uncommitted => format!(
            "Graph: lane {} of {} · not committed",
            graph.node_lane() + 1,
            graph.lanes()
        ),
    };
    div()
        .id(identity::graph_cell(id))
        .role(Role::Image)
        .test_support()
        .aria_label(label)
        .relative()
        .flex_shrink_0()
        .h_full()
        // The gutter is one width for the whole loaded history, so every
        // row's subject starts on the same spine whichever lanes the row uses.
        .w(lane_width * gutter_lanes.max(graph.lanes()) as f32)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| paint.paint(bounds, window),
            )
            .size_full(),
        )
        .into_any_element()
}

#[derive(Debug, PartialEq, Eq)]
enum Pill<'a> {
    Ref {
        reference: &'a CommitRef,
        twins: Vec<&'a CommitRef>,
        checked_out: bool,
    },
    Tags(Vec<&'a CommitRef>),
}

fn pills<'a>(refs: &'a [CommitRef], checked_out: Option<&str>) -> Vec<Pill<'a>> {
    let is_checked_out = |reference: &CommitRef| checked_out == Some(reference.name());
    let local =
        |reference: &&CommitRef| matches!(reference.kind(), RefKind::LocalBranch | RefKind::Head);
    let remote = |reference: &&CommitRef| reference.kind() == RefKind::RemoteTracking;
    let tags: Vec<&CommitRef> = refs
        .iter()
        .filter(|reference| reference.kind() == RefKind::Tag)
        .collect();
    let mut locals: Vec<&CommitRef> = refs.iter().filter(local).collect();
    // A kind this version does not know is drawn as a branch is.
    locals.extend(
        refs.iter()
            .filter(|reference| !local(reference) && !remote(reference))
            .filter(|reference| reference.kind() != RefKind::Tag),
    );
    locals.sort_by_key(|reference| !is_checked_out(reference));
    let twin_of = |remote: &CommitRef, local: &CommitRef| {
        local.kind() == RefKind::LocalBranch
            && remote
                .display()
                .split_once('/')
                .is_some_and(|(_, name)| name == local.display())
    };
    let mut pills: Vec<Pill> = locals
        .iter()
        .map(|reference| Pill::Ref {
            reference,
            twins: refs
                .iter()
                .filter(remote)
                .filter(|remote| twin_of(remote, reference))
                .collect(),
            checked_out: is_checked_out(reference),
        })
        .collect();
    pills.extend(
        refs.iter()
            .filter(remote)
            .filter(|remote| !locals.iter().any(|local| twin_of(remote, local)))
            .map(|reference| Pill::Ref {
                reference,
                twins: Vec::new(),
                checked_out: false,
            }),
    );
    match tags.len() {
        0 => {}
        1 => pills.push(Pill::Ref {
            reference: tags[0],
            twins: Vec::new(),
            checked_out: false,
        }),
        _ => pills.push(Pill::Tags(tags)),
    }
    pills
}

const SHOWN_PILLS: usize = 2;

fn pill_names(pill: &Pill) -> Vec<String> {
    match pill {
        Pill::Ref {
            reference, twins, ..
        } => std::iter::once(reference.display())
            .chain(twins.iter().map(|twin| twin.display()))
            .collect(),
        Pill::Tags(tags) => tags.iter().map(|tag| tag.display()).collect(),
    }
}

fn pill_colour(pill: &Pill, node_colour: usize) -> usize {
    match pill {
        Pill::Ref { reference, .. } => match reference.kind() {
            RefKind::Head | RefKind::Tag => node_colour,
            _ => ref_colour(reference.name()),
        },
        Pill::Tags(_) => node_colour,
    }
}

fn more_pill(
    entry: &HistoryEntry,
    rest: &[Pill],
    colour: Hsla,
    theme: &gpui_kit::component::Theme,
    quiet: bool,
) -> AnyElement {
    let names: Vec<String> = rest.iter().flat_map(pill_names).collect();
    let icon = match rest.first() {
        Some(Pill::Ref { reference, .. }) => match reference.kind() {
            RefKind::Tag => IconName::Tag,
            RefKind::RemoteTracking => IconName::Cloud,
            _ => IconName::GitBranch,
        },
        _ => IconName::Tag,
    };
    let name = format!("{} more: {}", rest.len(), names.join(", "));
    let mut listed = names
        .iter()
        .take(TOOLTIP_TAGS)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if names.len() > TOOLTIP_TAGS {
        listed.push_str(&format!("\nand {} more", names.len() - TOOLTIP_TAGS));
    }
    div()
        .id(identity::ref_overflow(&entry.comparison_id()))
        .test_support()
        .aria_label(name)
        .when(!quiet, |this| {
            this.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(listed.clone()).build(window, cx)
            })
        })
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(proofread_theme::at_base(3.))
        .h(proofread_theme::at_base(16.))
        .px(proofread_theme::at_base(5.))
        .rounded(theme.radius)
        .bg(colour.opacity(proofread_theme::REF_TINT))
        .text_size(proofread_theme::SMALL)
        .text_color(theme.foreground)
        .child(
            Icon::new(icon)
                .size(proofread_theme::at_base(10.))
                .flex_shrink_0()
                .text_color(colour),
        )
        .child(format!("+{}", rest.len()))
        .into_any_element()
}

const TOOLTIP_TAGS: usize = 12;

fn ref_pill(
    entry: &HistoryEntry,
    pill: &Pill,
    colour: Hsla,
    theme: &gpui_kit::component::Theme,
    menus: &RowMenus,
    quiet: bool,
) -> AnyElement {
    let commit = entry.comparison_id();
    let branch = match pill {
        Pill::Ref { reference, .. }
            if matches!(
                reference.kind(),
                RefKind::LocalBranch | RefKind::RemoteTracking
            ) =>
        {
            Some(reference.name().to_owned())
        }
        _ => None,
    };
    let (element_id, name, icon, text, twinned, solid, tooltip) = match pill {
        Pill::Ref {
            reference,
            twins,
            checked_out,
        } => {
            let display = reference.display();
            let (icon, mut name) = match reference.kind() {
                RefKind::Tag => (Some(IconName::Tag), format!("tag {display}")),
                RefKind::RemoteTracking => (Some(IconName::Cloud), display.clone()),
                RefKind::Head => (None, display.clone()),
                _ => (Some(IconName::GitBranch), display.clone()),
            };
            if *checked_out {
                name.push_str(" · checked out");
            }
            for twin in twins {
                name.push_str(&format!(" · also {}", twin.display()));
            }
            let tooltip = (!twins.is_empty()).then(|| {
                std::iter::once(display.clone())
                    .chain(twins.iter().map(|twin| twin.display()))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            (
                identity::ref_chip(&commit, reference.name()),
                name,
                icon,
                display,
                !twins.is_empty(),
                *checked_out,
                tooltip,
            )
        }
        Pill::Tags(tags) => {
            let names: Vec<String> = tags.iter().map(|tag| tag.display()).collect();
            let mut listed = names
                .iter()
                .take(TOOLTIP_TAGS)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if names.len() > TOOLTIP_TAGS {
                listed.push_str(&format!("\nand {} more", names.len() - TOOLTIP_TAGS));
            }
            (
                identity::ref_chip(&commit, "refs/tags/"),
                format!("{} tags: {}", names.len(), names.join(", ")),
                Some(IconName::Tag),
                names.len().to_string(),
                false,
                false,
                Some(listed),
            )
        }
    };
    let (fill, text_colour, icon_colour) = if solid {
        (colour, theme.background, theme.background)
    } else {
        (
            colour.opacity(proofread_theme::REF_TINT),
            theme.foreground,
            colour,
        )
    };
    let symbol = |icon: IconName| {
        Icon::new(icon)
            .size(proofread_theme::at_base(10.))
            .flex_shrink_0()
            .text_color(icon_colour)
    };
    let pill = div()
        .id(element_id)
        .test_support()
        .aria_label(name)
        .when_some(tooltip.filter(|_| !quiet), |this, tooltip| {
            this.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
        })
        .map(|this| {
            if solid {
                this.flex_shrink_0()
            } else {
                this.min_w(rems(PILL_MIN_REMS))
            }
        })
        .max_w(proofread_theme::at_base(210.))
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(proofread_theme::at_base(3.))
        .h(proofread_theme::at_base(16.))
        .px(proofread_theme::at_base(5.))
        .rounded(theme.radius)
        .bg(fill)
        .text_size(proofread_theme::SMALL)
        .text_color(text_colour)
        .when(solid, |this| this.font_semibold())
        .children(icon.map(symbol))
        .child(div().min_w_0().truncate().child(text))
        .when(twinned, |this| this.child(symbol(IconName::Cloud)));
    match branch {
        Some(reference) => {
            let reveal = menus.reveal.clone();
            pill.on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                reveal(&reference, cx);
            })
            .into_any_element()
        }
        None => pill.into_any_element(),
    }
}

fn subject_is_cut(
    entry: &HistoryEntry,
    hints: &RowHints,
    gutter_lanes: usize,
    window: &Window,
) -> bool {
    let rem = window.rem_size();
    // The row's padding, the gap after the graph, the gutter, and the scrollbar's lane.
    let around = rem
        * (proofread_theme::at_base(4.).0
            + proofread_theme::INSET.0
            + 0.5
            + 1.
            + LANE_WIDTH_REMS * gutter_lanes as f32);
    let room = hints.column - around;
    let style = window.text_style();
    let text: gpui_kit::SharedString = entry.subject().replace('\n', " ").into();
    let run = style.to_run(text.len());
    let width = window
        .text_system()
        .shape_line(text, proofread_theme::BODY.to_pixels(rem), &[run], None)
        .width;
    width > room
}

const PILL_MIN_REMS: f32 = proofread_theme::at_base(46.).0;

pub fn unread_row(index: usize, window: &Window) -> AnyElement {
    let row_height = window.rem_size() * ROW_HEIGHT_REMS;
    div()
        .id(identity::unread_row(index))
        .role(Role::ListItem)
        .test_support()
        .aria_label("Reading this commit…")
        .flex_shrink_0()
        .w_full()
        .h(row_height)
        .flex()
        .flex_col()
        .justify_center()
        .gap(proofread_theme::at_base(6.))
        // A one-lane graph gutter's place, so the bars start where a subject
        // usually does.
        .pl(proofread_theme::at_base(37.))
        .pr(proofread_theme::INSET)
        .child(
            Skeleton::new()
                .h(proofread_theme::at_base(10.))
                .w(relative(0.7)),
        )
        .child(
            Skeleton::new()
                .secondary()
                .h(proofread_theme::at_base(8.))
                .w(relative(0.4)),
        )
        .into_any_element()
}

pub struct UncommittedSelection {
    pub selected: bool,
    pub menu_target: bool,
    pub list_has_keyboard: bool,
    pub on_select: SelectHandler,
    pub menu: MenuBuilder,
    /// As [`RowMenus::keyboard`]: held by the row while it is selected.
    pub keyboard: Option<FocusHandle>,
}

#[allow(clippy::too_many_arguments)]
pub fn uncommitted_row(
    id: &ComparisonId,
    title: &str,
    meta: &str,
    graph: &GraphRow,
    gutter_lanes: usize,
    selection: UncommittedSelection,
    sought: Sought<'_>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem = window.rem_size();
    let UncommittedSelection {
        selected,
        menu_target,
        list_has_keyboard,
        on_select,
        menu,
        keyboard,
    } = selection;
    let chosen = id.clone();
    div()
        .id(identity::commit_row(id))
        .role(Role::ListItem)
        .test_support()
        .aria_label(format!("{title} · {meta}"))
        .aria_selected(selected || menu_target)
        .flex_shrink_0()
        .w_full()
        .h(rem * ROW_HEIGHT_REMS)
        .flex()
        .items_center()
        .gap_2()
        .pl(proofread_theme::at_base(4.))
        .pr(proofread_theme::INSET)
        .relative()
        .text_color(theme.foreground)
        .map(|this| {
            if selected || menu_target {
                this.bg(theme.list_active)
            } else {
                this.hover(|style| style.bg(theme.list_hover))
            }
        })
        .when(menu_target || (selected && list_has_keyboard), |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(theme.ring),
            )
        })
        .child(graph_cell(
            id,
            graph,
            gutter_lanes,
            Node::Uncommitted,
            cx,
            rem,
        ))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.)) // house-lint: allow raw-px a one-pixel gap, no spacing token this small
                .when(sought.is_passed(), |this| this.opacity(PASSED_OPACITY))
                .child(
                    div()
                        .id(identity::row_subject(id))
                        .test_support()
                        .aria_label(title.to_owned())
                        .min_w_0()
                        .truncate()
                        .when(selected, |this| this.font_semibold())
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .id(identity::row_meta(id))
                        .test_support()
                        .aria_label(meta.to_owned())
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(meta.to_owned()),
                ),
        )
        .on_click(move |_: &ClickEvent, window, cx| on_select(&chosen, window, cx))
        .when_some(selected.then_some(keyboard).flatten(), |this, focus| {
            this.track_focus(&focus)
        })
        .context_menu(move |popup, window, cx| menu(popup, window, cx))
        .into_any_element()
}

/// The row over a list of commits that stands for all of them.
#[allow(clippy::too_many_arguments)]
pub fn every_commit_row(
    title: &str,
    meta: &str,
    gutter_lanes: usize,
    selected: bool,
    list_has_keyboard: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem = window.rem_size();
    div()
        .id("proofread-every-commit-row")
        .role(Role::ListItem)
        .test_support()
        .aria_label(format!("{title} · {meta}"))
        .aria_selected(selected)
        .flex_shrink_0()
        .w_full()
        .h(rem * ROW_HEIGHT_REMS)
        .flex()
        .items_center()
        .gap_2()
        .pl(proofread_theme::at_base(4.))
        .pr(proofread_theme::INSET)
        .relative()
        .text_color(theme.foreground)
        .map(|this| {
            if selected {
                this.bg(theme.list_active)
            } else {
                this.hover(|style| style.bg(theme.list_hover))
            }
        })
        .when(selected && list_has_keyboard, |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(theme.ring),
            )
        })
        .child(
            div()
                .flex_shrink_0()
                .w(rem * (LANE_WIDTH_REMS * gutter_lanes as f32)),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.)) // house-lint: allow raw-px a one-pixel gap, no spacing token this small
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::BODY)
                        .when(selected, |this| this.font_semibold())
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(meta.to_owned()),
                ),
        )
        .on_click(on_click)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub fn commit_row(
    entry: &HistoryEntry,
    graph: &GraphRow,
    gutter_lanes: usize,
    checked_out: Option<&str>,
    selection: RowSelection,
    now: i64,
    menus: &RowMenus,
    hints: RowHints<'_>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem = window.rem_size();
    let row_height = rem * ROW_HEIGHT_REMS;
    let RowSelection {
        selected,
        in_range,
        menu_target,
        previewed,
        list_has_keyboard,
        pulse,
        on_select,
        on_extend,
    } = selection;
    let look = proofread_theme::look(cx);
    let here = entry
        .refs()
        .iter()
        .any(|reference| checked_out == Some(reference.name()));
    let cell = graph_cell(
        &entry.comparison_id(),
        graph,
        gutter_lanes,
        Node::Commit {
            parents: entry.parents().len(),
            filled: here || in_range || previewed,
        },
        cx,
        rem,
    );
    let all = pills(entry.refs(), checked_out);
    let colour = |pill: &Pill| look.lane(pill_colour(pill, graph.node_colour()));
    let mut refs: Vec<AnyElement> = all
        .iter()
        .take(SHOWN_PILLS)
        .map(|pill| ref_pill(entry, pill, colour(pill), theme, menus, hints.quiet))
        .collect();
    if all.len() > SHOWN_PILLS {
        let rest = &all[SHOWN_PILLS..];
        refs.push(more_pill(entry, rest, colour(&rest[0]), theme, hints.quiet));
    }
    let id = entry.comparison_id();
    let age = proofread_clock::relative(now, entry.authored_seconds());
    let mut meta = format!("{} · {age}", entry.author());
    if let Some(files) = hints.files {
        let s = if files == 1 { "" } else { "s" };
        meta.push_str(&format!(" · {files} file{s}"));
    }
    let (found_in_subject, found) = match hints.sought {
        Sought::Found { subject, lines } => {
            match lines {
                0 => {}
                1 => meta.push_str(" · 1 line"),
                lines => meta.push_str(&format!(" · {lines} lines")),
            }
            (subject, true)
        }
        Sought::Unasked | Sought::Passed => (&[][..], false),
    };
    let full_date = format!("Authored {}", entry.authored_at());
    let full_id = entry.oid().to_owned();
    let hover_text = format!("{full_id}\n{full_date}");
    div()
        .id(identity::commit_row(&id))
        .role(Role::ListItem)
        .test_support()
        .aria_label(format!(
            "{} · {} · {} · {age} · commit {full_id} · {}{}",
            entry.short_oid(),
            entry.subject(),
            entry.author(),
            full_date.to_lowercase(),
            if found {
                format!(" · {FOUND_LABEL}")
            } else {
                String::new()
            }
        ))
        .aria_selected(selected || in_range || menu_target)
        .when(
            !hints.quiet && subject_is_cut(entry, &hints, gutter_lanes, window),
            |this| {
                this.tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(hover_text.clone()).build(window, cx)
                })
            },
        )
        .flex_shrink_0()
        // The column's width, whatever the row says: a long subject is cut to it
        // instead of making the row wider than the column that holds it.
        .w_full()
        .h(row_height)
        .flex()
        .items_center()
        .gap_2()
        .pl(proofread_theme::at_base(4.))
        .pr(proofread_theme::INSET)
        .text_color(theme.foreground)
        .when(selected || menu_target, |this| this.bg(theme.list_active))
        .when(
            (in_range || previewed) && !selected && !menu_target,
            |this| this.bg(look.range_fill),
        )
        .when(
            !selected && !in_range && !previewed && !menu_target,
            |this| this.hover(|style| style.bg(theme.list_hover)),
        )
        .relative()
        .when(pulse, |this| {
            this.child(reveal_pulse(theme.ring, &id, cx.reduce_motion()))
        })
        // Paint the ring behind the graph without insetting its canvas: the
        // lane strokes must reach the next row even while this row has focus.
        .when(menu_target || (selected && list_has_keyboard), |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(theme.ring),
            )
        })
        .child(cell)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.)) // house-lint: allow raw-px a one-pixel gap, no spacing token this small
                .when(hints.sought.is_passed(), |this| {
                    this.opacity(PASSED_OPACITY)
                })
                .child(
                    div()
                        .id(identity::row_subject(&entry.comparison_id()))
                        .test_support()
                        .aria_label(entry.subject().to_owned())
                        .min_w_0()
                        .truncate()
                        .text_size(proofread_theme::BODY)
                        .when(here || selected, |this| this.font_semibold())
                        .child(marked(entry.subject(), found_in_subject, theme.primary)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .id(identity::row_meta(&entry.comparison_id()))
                                .test_support()
                                .aria_label(meta.clone())
                                .flex_1()
                                .min_w(rems(META_MIN_REMS))
                                .truncate()
                                .text_size(proofread_theme::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(meta),
                        )
                        .when(!refs.is_empty(), |this| {
                            this.child(
                                // Laid from the left, so when even the
                                // narrowest pills do not fit, the last are cut
                                // and the checkout's, which comes first, stays.
                                div()
                                    .flex()
                                    .gap_1()
                                    .min_w_0()
                                    .max_w(relative(REFS_SHARE))
                                    .overflow_hidden()
                                    .children(refs),
                            )
                        }),
                ),
        )
        .on_click(
            move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                if event.modifiers().shift {
                    on_extend(&id, window, cx);
                } else {
                    on_select(&id, window, cx);
                }
            },
        )
        .on_hover({
            let hover = menus.hover.clone();
            move |hovered: &bool, _: &mut Window, cx: &mut App| {
                if *hovered {
                    hover(cx);
                }
            }
        })
        .when_some(
            selected.then(|| menus.keyboard.clone()).flatten(),
            |this, focus| this.track_focus(&focus),
        )
        .context_menu({
            let row = menus.row.clone();
            move |menu, window, cx| row(menu, window, cx)
        })
        .into_any_element()
}
