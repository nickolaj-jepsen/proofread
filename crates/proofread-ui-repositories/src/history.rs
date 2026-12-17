//! The history pane's comparison list.
//!
//! Rows are selectable list items, not buttons: the pane owns a single
//! keyboard focus and Arrow/Home/End move the persistent selection, while a
//! pointer click on a row requests the same selection. A row's identity comes
//! from its comparison, never its position. A forge source's reviews appear as
//! labelled groups above their comparisons; the sample's commits appear
//! directly, as they always have.
//!
//! The source supplies only data and short human labels ([`ReviewSection`]);
//! the elements, identities, and selection are the pane's own, so an extension
//! cannot replace the review UI hierarchy.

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

/// The height one commit row occupies, in rems.
///
/// The virtualized list is told this height for every row, so the row itself is
/// given the same definite height: measured and declared geometry cannot drift.
/// It is the boards' 44 px row: the subject over its refs, author, age and id.
pub const ROW_HEIGHT_REMS: f32 = 44. / 12.;

/// The width one graph lane occupies, in rems: room for a line on each side of
/// a node without the lines crowding.
const LANE_WIDTH_REMS: f32 = 14. / 12.;

/// The graph line's thickness, in rems.
///
/// The resolved value never goes below one physical pixel, which is the one
/// documented pixel boundary here: a thinner line would not be drawn.
const STROKE_REMS: f32 = 2. / 12.;

/// The most of the second line the refs take, so the author always shows.
const REFS_SHARE: f32 = 0.72;

/// The narrowest the author and age are cut to beside the refs, in rems.
const META_MIN_REMS: f32 = 8.;

/// The diameter of a commit's node, in rems.
const DOT_REMS: f32 = 9. / 12.;

/// What opens a menu: it fills the popup the way its owner needs.
pub type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// What reveals the branch named by a full reference name.
pub type RevealHandler = Rc<dyn Fn(&str, &mut App)>;

/// The menus one commit row opens, built by the window that owns what they
/// do: the row, which holds only where they open from.
///
/// The row's menu opens from a right click and from the keyboard (through
/// `keyboard`, see below). A click on a branch pill opens none: it reveals the
/// pill's ref, as the sidebar's row does.
#[derive(Clone)]
pub struct RowMenus {
    /// The menu for the commit, from a right click on its row.
    pub row: MenuBuilder,
    /// Reveal the branch named by a full reference name, from a click on its
    /// pill.
    pub reveal: RevealHandler,
    /// Called as the pointer comes onto the row, so what the menu says can be
    /// read before it is asked for.
    pub hover: Rc<dyn Fn(&mut App)>,
    /// A focus handle the *selected* row holds, so the window can put the
    /// keyboard inside it and open the row's menu as Shift+F10 does there.
    pub keyboard: Option<FocusHandle>,
}

/// What decides whether a row explains itself with a tooltip.
#[derive(Clone, Copy)]
pub struct RowHints {
    /// A popup is open: no tooltip is drawn, because the Kit draws tooltips
    /// above popups and would cover the menu's first items.
    pub quiet: bool,
    /// The width of the list the row is in.
    pub column: Pixels,
}

/// A request from a row to select one comparison.
pub type SelectHandler = Rc<dyn Fn(&ComparisonId, &mut Window, &mut App)>;

/// Where one commit row stands in the history's selection, and what a click
/// on it asks for: a plain click selects the row alone, a Shift-click extends
/// a range of commits to it.
#[derive(Clone)]
pub struct RowSelection {
    /// The row is the selection: the commit on screen, and a range's end.
    pub selected: bool,
    /// The row is inside a range of commits, its end included.
    pub in_range: bool,
    /// A menu is open on the row: it is marked as the selection is, so the
    /// reviewer sees what the menu is about, until the menu closes.
    pub menu_target: bool,
    /// The item highlighted in an open menu would review the commit: it takes
    /// the range's tint, and falls back when the menu closes.
    pub previewed: bool,
    /// The history list, or a row in it, holds the keyboard: the selected row
    /// then shows the keyboard's place.
    pub list_has_keyboard: bool,
    /// The row was just revealed from the sidebar: a short pulse says where the
    /// selection went. With reduced motion the tint is shown still for the same
    /// moment, so the fill changes once and nothing animates.
    pub pulse: bool,
    /// A plain click on the row.
    pub on_select: SelectHandler,
    /// A Shift-click on the row.
    pub on_extend: SelectHandler,
}

/// How long the revealed row's pulse lasts.
pub const PULSE: std::time::Duration = std::time::Duration::from_millis(600);

/// The tint laid over a row a reveal landed on: it fades out over [`PULSE`], or,
/// with reduced motion, stays as it is until the caller takes it away.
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

/// One review's identity and context, as its header states them.
pub struct ReviewHeader {
    id: String,
    title: String,
    context: String,
}

impl ReviewHeader {
    /// A header naming the review `id`, its `title`, and the `context` it was
    /// opened in.
    pub fn new(id: String, title: String, context: String) -> Self {
        Self { id, title, context }
    }
}

/// One selectable comparison row.
pub struct ComparisonRow {
    id: ComparisonId,
    /// The row's accessible name.
    label: String,
    /// The row's first, prominent line.
    title: String,
    /// The row's second, muted line.
    secondary: String,
}

impl ComparisonRow {
    /// A row selecting `id`, named `label`, showing `title` over the muted
    /// `secondary` line.
    pub fn new(id: ComparisonId, label: String, title: String, secondary: String) -> Self {
        Self {
            id,
            label,
            title,
            secondary,
        }
    }

    /// The comparison this row selects.
    pub fn id(&self) -> &ComparisonId {
        &self.id
    }
}

/// One review and its comparisons, in the order the source supplied them.
pub struct ReviewSection {
    /// A stable key for this review's elements.
    key: String,
    /// The review's identity and context; absent for the sample's commits,
    /// which the history already lists one row each.
    header: Option<ReviewHeader>,
    rows: Vec<ComparisonRow>,
}

impl ReviewSection {
    /// A section keyed `key` for its elements, under `header` when the review
    /// has one, listing `rows` in order.
    pub fn new(key: String, header: Option<ReviewHeader>, rows: Vec<ComparisonRow>) -> Self {
        Self { key, header, rows }
    }

    /// The section's comparison rows, in display order.
    pub fn rows(&self) -> &[ComparisonRow] {
        &self.rows
    }
}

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

/// How a row's place in the graph reads to assistive technology.
///
/// The cell is an image: its alternative text states the same facts the drawing
/// does — how many lanes the row has, where its node sits, how many parents it
/// has, and whether the line reaches it from above.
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

/// What one graph cell needs to paint itself, owned so the canvas can keep it.
struct GraphPaint {
    graph: GraphRow,
    look: Look,
    lane_width: Pixels,
    stroke: Pixels,
    dot: Pixels,
    checked_out: bool,
    /// The row is not a commit: its ring is dashed.
    uncommitted: bool,
}

impl GraphPaint {
    /// One stroke of the lane colour from `from` to `to`, bending through
    /// `ctrl` when it changes lane.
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

    /// Paint the row's lanes, the edges into and out of its node, and the node.
    ///
    /// Every lane keeps one colour from top to bottom, so a branch reads as one
    /// line however far it runs. An edge that changes lane is a curve in the
    /// colour of the lane further right: the side line that forks off or joins
    /// the line it came from. Lines stop at the node's ring, so the ring reads
    /// on any row fill.
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let graph = &self.graph;
        let x = |lane: usize| bounds.left() + self.lane_width * (lane as f32 + 0.5);
        let (top, bottom) = (bounds.top(), bounds.bottom());
        let center = bounds.center().y;
        let node = graph.node_lane();
        let radius = self.dot / 2.;
        let node_x = x(node);
        // Where an edge from `lane` meets the node's ring, from that side.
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

/// What a row's node stands for, which is how its ring is drawn.
#[derive(Clone, Copy)]
enum Node {
    /// A commit, filled when the checkout or a range holds it.
    Commit { parents: usize, filled: bool },
    /// Changes that are in no commit.
    Uncommitted,
}

/// The graph cell of one row: its lanes, edges, and node.
///
/// The cell is drawn from the row's own topology, so a merge shows two edges
/// and a continuing line shows its lane carried in from the row above. Lane
/// geometry is rem-derived; only the line's minimum thickness is physical.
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

/// What one pill beside a commit stands for.
#[derive(Debug, PartialEq, Eq)]
enum Pill<'a> {
    /// A branch, a remote-tracking branch, one tag or a detached `HEAD`, with
    /// the remote-tracking branches that name the same commit by the same
    /// name (`origin/topic` beside `topic`), which are drawn inside it.
    Ref {
        reference: &'a CommitRef,
        twins: Vec<&'a CommitRef>,
        checked_out: bool,
    },
    /// Two or more tags, drawn as one pill with their count.
    Tags(Vec<&'a CommitRef>),
}

/// A commit's refs as the pills its row draws, most telling first: the
/// checked-out branch, the other local branches (each with its remote twins),
/// the remote-tracking branches with no local twin here, then the tags.
///
/// A row has room for few names, so a branch and its remote twin are one
/// pill, and a commit with many tags (a release that tags every unit) shows
/// one tag pill with a count instead of a pill per tag.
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

/// How many pills a row draws before the rest become one count ("+2"): the
/// checkout's (it comes first) and one more, so the subject and the age keep
/// their room in the column.
const SHOWN_PILLS: usize = 2;

/// What one pill names, for the count that stands for it.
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

/// The colour one pill is tinted with: a branch's own, by its name, so two
/// branches naming one commit — or a named tip another branch's line runs
/// into — are told apart by colour as well as by name. A tag and a detached
/// `HEAD` keep the commit's own colour: neither names a branch whose line
/// could be followed away from it.
fn pill_colour(pill: &Pill, node_colour: usize) -> usize {
    match pill {
        Pill::Ref { reference, .. } => match reference.kind() {
            RefKind::Head | RefKind::Tag => node_colour,
            // A branch, a remote-tracking branch, and a kind this version does
            // not know, which is drawn as a branch is.
            _ => ref_colour(reference.name()),
        },
        Pill::Tags(_) => node_colour,
    }
}

/// The count that stands for the pills past the first two: the first one's
/// symbol, colour and "+N", with every name they hold in its accessible name
/// and its tooltip.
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
        .gap(rems(3. / 12.))
        .h(rems(16. / 12.))
        .px(rems(5. / 12.))
        .rounded(theme.radius)
        .bg(colour.opacity(proofread_theme::REF_TINT))
        .text_size(proofread_theme::SMALL)
        .text_color(theme.foreground)
        .child(
            Icon::new(icon)
                .size(rems(10. / 12.))
                .flex_shrink_0()
                .text_color(colour),
        )
        .child(format!("+{}", rest.len()))
        .into_any_element()
}

/// The most tag names a tag pill's tooltip lists before it says how many more.
const TOOLTIP_TAGS: usize = 12;

/// One pill beside a commit: tinted with the colour of what it names ([`pill_colour`]),
/// with a symbol for its kind, so names can be told apart by shape as well as
/// by the words. The checked-out branch (or a detached `HEAD`) is the one solid pill
/// and never gives up its width, so where the checkout stands is found at a
/// glance; the others shrink to a few letters at least and clip their own
/// content, so a crowded row cuts names instead of drawing them over each other.
fn ref_pill(
    entry: &HistoryEntry,
    pill: &Pill,
    colour: Hsla,
    theme: &gpui_kit::component::Theme,
    menus: &RowMenus,
    quiet: bool,
) -> AnyElement {
    let commit = entry.comparison_id();
    // A branch's pill reveals that branch; a tag's and the detached head's
    // go nowhere.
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
            .size(rems(10. / 12.))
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
        .max_w(rems(16.))
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(rems(3. / 12.))
        .h(rems(16. / 12.))
        .px(rems(5. / 12.))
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
            // A pill is a label that goes where it names: the click is the
            // sidebar's, and the row under it is not selected as well.
            pill.on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                reveal(&reference, cx);
            })
            .into_any_element()
        }
        None => pill.into_any_element(),
    }
}

/// Whether the row's line cuts its subject: the width it has beside the graph
/// and the padding, against the subject's own width as the line would draw it.
fn subject_is_cut(
    entry: &HistoryEntry,
    hints: &RowHints,
    gutter_lanes: usize,
    window: &Window,
) -> bool {
    let rem = window.rem_size();
    // The row's padding, the gap after the graph, the gutter, and the scrollbar's lane.
    let around = rem * (4. / 12. + 10. / 12. + 0.5 + 1. + LANE_WIDTH_REMS * gutter_lanes as f32);
    let room = hints.column - around;
    let style = window.text_style();
    let text: gpui_kit::SharedString = entry.subject().replace('\n', " ").into();
    let run = style.to_run(text.len());
    let width = window
        .text_system()
        .shape_line(text, style.font_size.to_pixels(rem), &[run], None)
        .width;
    width > room
}

/// The narrowest a pill that is not the checkout's shrinks to: its symbol and
/// a few letters of its name.
const PILL_MIN_REMS: f32 = 3.5;

/// The row at `index` of a history whose commit there has not been read yet.
///
/// The list is as long as the whole history, so a reader can scroll or drag
/// past what was read. Such a row holds the place of the commit while it is
/// read: a commit row's height and the shape of its two lines, with nothing
/// to choose.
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
        .gap(rems(6. / 12.))
        // A one-lane graph gutter's place, so the bars start where a subject
        // usually does.
        .pl(rems(37. / 12.))
        .pr(rems(10. / 12.))
        .child(Skeleton::new().h(rems(10. / 12.)).w(relative(0.7)))
        .child(
            Skeleton::new()
                .secondary()
                .h(rems(8. / 12.))
                .w(relative(0.4)),
        )
        .into_any_element()
}

/// Where a row of uncommitted changes stands in the history's selection. It is
/// in no range of commits and opens no menu.
pub struct UncommittedSelection {
    /// The row is the selection.
    pub selected: bool,
    /// The history list, or a row in it, holds the keyboard.
    pub list_has_keyboard: bool,
    /// A click on the row.
    pub on_select: SelectHandler,
}

/// What a checkout has not committed, as a row above the commit it stands on.
///
/// It is drawn as a commit's row is, so the graph reads through it, with a
/// dashed node because it is not one: it has no id, author or age, and no menu.
/// `title` names it and `meta` says how much there is.
#[allow(clippy::too_many_arguments)]
pub fn uncommitted_row(
    id: &ComparisonId,
    title: &str,
    meta: &str,
    graph: &GraphRow,
    gutter_lanes: usize,
    selection: UncommittedSelection,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem = window.rem_size();
    let UncommittedSelection {
        selected,
        list_has_keyboard,
        on_select,
    } = selection;
    let chosen = id.clone();
    div()
        .id(identity::commit_row(id))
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
        .pl(rems(4. / 12.))
        .pr(rems(10. / 12.))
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
        .into_any_element()
}

/// One commit of the open repository: its graph cell, refs, and metadata.
///
/// The graph is this row, not a picture beside a separate list: the lane the
/// commit sits in, the edges into and out of it, and the commit's own labels are
/// one element with one identity, so paging and re-rendering cannot separate
/// them. The subject has the first line to itself; the second is the author
/// and age, then the refs at the line's end, so they can be scanned down one
/// edge and take most of the line when a commit has several. The short id is
/// in the row's name and its tooltip.
///
/// `checked_out` is the full name of the ref the checkout stands on
/// (`refs/heads/main`, or `HEAD` when detached): its commit's node is filled,
/// its pill is solid and its subject is heavier. `now` is the moment, in Unix
/// seconds, the commit's age is read against.
#[allow(clippy::too_many_arguments)]
pub fn commit_row(
    entry: &HistoryEntry,
    graph: &GraphRow,
    gutter_lanes: usize,
    checked_out: Option<&str>,
    selection: RowSelection,
    now: i64,
    menus: &RowMenus,
    hints: RowHints,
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
    // A range's nodes are filled as the checkout's is, so the commits it
    // holds read down the graph as well as across the rows.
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
    let meta = format!("{} · {age}", entry.author());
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
        .aria_selected(selected || in_range || menu_target)
        // The id and the date are in the header: a row says them only when the
        // line has cut its subject, and never while a popup is open.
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
        .pl(rems(4. / 12.))
        .pr(rems(10. / 12.))
        // Four states, each its own fill in both themes: hover is the faint
        // grey, the selection a blue tint, and a range's other rows the same
        // tint at about half strength, so the range's end, the commit on
        // screen, still reads as the active row.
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
                .child(
                    div()
                        .id(identity::row_subject(&entry.comparison_id()))
                        .test_support()
                        .aria_label(entry.subject().to_owned())
                        .min_w_0()
                        .truncate()
                        .when(here || selected, |this| this.font_semibold())
                        .child(entry.subject().to_owned()),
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
