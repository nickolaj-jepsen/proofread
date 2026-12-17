//! The commit graph's lane model: topology in, drawable rows out.
//!
//! The model is pure: it receives the commits in display order with their
//! parents and returns, for each row, which lanes the row must draw and where
//! this commit's node sits. It owns no window, no Git handle, and no element.
//!
//! # Why a carried model
//!
//! History arrives one bounded page at a time, so lanes must be computed
//! incrementally: the occupancy left by the previous row is the input to the
//! next. That is also what makes a page boundary invisible — the edge that
//! enters page two was decided while page one was read — and it means a render
//! never recomputes lanes for a long history.
//!
//! Lane indices are never compacted. A slot becomes free when its commit has no
//! parent left to expect, and the next new tip reuses the lowest free slot, so
//! a lane keeps its column for as long as it continues and a row's lane is
//! stable across re-rendering, re-reading, and further pages.
//!
//! # The trunk
//!
//! The checkout's own commit can hold the leftmost lane before its row is
//! reached ([`GraphLanes::with_trunk`]), so the line the reader stands on runs
//! straight down the left edge, and branches newer than it sit to its right
//! instead of pushing it over. Until its commit's row, the held lane draws
//! nothing.

/// One row of the graph, as the renderer needs it.
///
/// A line enters the row from above wherever `incoming` names a lane, reaches
/// the commit's node where `joins` does, and leaves from the node towards each
/// `parent_lanes` entry. A lane in `incoming` that is not a join passes through
/// the row from top to bottom, which is how a continuing line and a parent lane
/// above the node are both drawn; those and the parent lanes are every line
/// that continues below the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    lanes: usize,
    node_lane: usize,
    incoming: Vec<usize>,
    joins: Vec<usize>,
    parent_lanes: Vec<usize>,
    /// The colour each lane's line has entering the row, by lane.
    colours_in: Vec<usize>,
    /// The colour each lane's line has leaving the row, by lane.
    colours_out: Vec<usize>,
    node_colour: usize,
}

impl GraphRow {
    /// How many lanes this row has to draw, left to right.
    pub fn lanes(&self) -> usize {
        self.lanes
    }

    /// The lane this commit's node sits in.
    pub(crate) fn node_lane(&self) -> usize {
        self.node_lane
    }

    /// The colour (an index into the theme's lane colours) of the node's line:
    /// the branch it belongs to, not the lane it happens to sit in.
    pub fn node_colour(&self) -> usize {
        self.node_colour
    }

    /// The colour of the line in `lane` where it enters the row.
    pub(crate) fn colour_in(&self, lane: usize) -> usize {
        self.colours_in.get(lane).copied().unwrap_or(0)
    }

    /// The colour of the line in `lane` where it leaves the row.
    pub(crate) fn colour_out(&self, lane: usize) -> usize {
        self.colours_out.get(lane).copied().unwrap_or(0)
    }

    /// The lanes whose line enters the row from above.
    pub(crate) fn incoming(&self) -> &[usize] {
        &self.incoming
    }

    /// The lanes whose line reaches this commit's node from above.
    ///
    /// Includes the node's own lane when the commit continues a line that
    /// entered the row, so a straight run of commits is drawn as one line.
    pub(crate) fn joins(&self) -> &[usize] {
        &self.joins
    }

    /// The lanes this commit's parents occupy below the row, in parent order.
    ///
    /// Empty for a root commit; a merge has one entry per parent.
    pub(crate) fn parent_lanes(&self) -> &[usize] {
        &self.parent_lanes
    }
}

/// The lanes the graph is currently drawing, carried from row to row.
#[derive(Clone, Debug, Default)]
pub struct GraphLanes {
    /// The commit each lane is waiting for, left to right.
    lanes: Vec<Option<String>>,
    /// Whether lane 0 is held for the trunk's commit, whose row is not read
    /// yet: the lane is not free, and no line is drawn in it.
    trunk_held: bool,
    /// The colour of each lane's line, by lane, set where the line starts.
    colours: Vec<usize>,
}

/// The colour a branch's line and pills are drawn in: a stable hash of its
/// name into the theme's lane colours, so it does not depend on the lane the
/// branch takes, on which branches are shown, or on the order they are read
/// in. A remote-tracking branch has its local twin's colour.
pub fn ref_colour(name: &str) -> usize {
    let short = short_name(name);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in short.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash % proofread_theme::GRAPH_LANE_COLOURS as u64) as usize
}

/// A ref's name without `refs/heads/`, `refs/remotes/<remote>/` or
/// `refs/tags/`, so a branch and its remote twin share one.
fn short_name(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("refs/remotes/") {
        return rest.split_once('/').map_or(rest, |(_, branch)| branch);
    }
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/tags/"))
        .unwrap_or(name)
}

impl GraphLanes {
    /// An empty graph, before any row.
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty graph whose leftmost lane is held for `trunk`, the commit the
    /// checkout stands on, so its line is the left edge from its row down.
    pub fn with_trunk(trunk: &str) -> Self {
        Self::with_trunk_ref(trunk, trunk)
    }

    /// As [`with_trunk`](Self::with_trunk), with the line coloured by the ref
    /// the checkout stands on.
    pub fn with_trunk_ref(trunk: &str, reference: &str) -> Self {
        Self {
            lanes: vec![Some(trunk.to_owned())],
            trunk_held: true,
            colours: vec![ref_colour(reference)],
        }
    }

    /// Record the next row down: the commit `oid` and the parents its edges lead
    /// to, first parent first.
    pub fn push(&mut self, oid: &str, parents: &[String]) -> GraphRow {
        self.push_refs(oid, parents, &[])
    }

    /// As [`push`](Self::push), for a commit that carries the branches `refs`
    /// (full names): a line that starts at this commit is coloured by them.
    pub fn push_refs(&mut self, oid: &str, parents: &[String], refs: &[&str]) -> GraphRow {
        let incoming = self.occupied();
        let colours_in = self.colours.clone();
        // The lanes that were already waiting for this commit reach its node.
        let mut joins: Vec<usize> = self
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, expected)| expected.as_deref() == Some(oid))
            .map(|(lane, _)| lane)
            .collect();
        // The trunk's commit takes the lane held for it, but no line reached
        // it there: the held lane drew nothing above this row.
        let trunk_here = self.trunk_held && joins.first() == Some(&0);
        if trunk_here {
            self.trunk_held = false;
            joins.remove(0);
        }
        let node_lane = match joins.first() {
            _ if trunk_here => 0,
            Some(lane) => *lane,
            // A tip nothing has referenced yet: the lowest free slot keeps
            // existing lanes where they are.
            None => self.free_lane(),
        };
        // Every lane that reached this commit is spent; the node's own lane is
        // re-used below for the commit's first parent.
        for lane in &joins {
            if *lane != node_lane {
                self.occupy(*lane, None);
            }
        }
        self.occupy(node_lane, None);
        // A line already running keeps its colour; one that starts here takes
        // its branch's, or the commit's when no branch names it. The held
        // trunk lane was coloured when it was held.
        let node_colour = if trunk_here || !joins.is_empty() {
            self.colour_of(node_lane)
        } else {
            refs.iter()
                .map(|name| short_name(name))
                .min()
                .map_or_else(|| ref_colour(oid), ref_colour)
        };
        self.colours[node_lane] = node_colour;

        // A parent already expected by a lane keeps that lane, so two children
        // of one commit draw one line down to it instead of two. The first
        // parent moves only leftwards, though: a line never steps right to
        // meet a branch that will join it lower down, so the trunk and every
        // line left of a branch run straight, and both lines meet at the
        // parent. Otherwise the first parent continues in the node's own lane
        // and each further parent takes a free slot.
        let mut parent_lanes: Vec<usize> = Vec::with_capacity(parents.len());
        for (index, parent) in parents.iter().enumerate() {
            let existing = self
                .lanes
                .iter()
                .position(|expected| expected.as_deref() == Some(parent.as_str()));
            let lane = match existing {
                Some(lane) if index > 0 || lane < node_lane => lane,
                _ if index == 0 => node_lane,
                _ => self.free_lane(),
            };

            // A commit whose parent is the trunk's draws a line to the held
            // lane, which carries it from here down.
            if lane == 0 {
                self.trunk_held = false;
            }
            self.occupy(lane, Some(parent.clone()));
            if existing != Some(lane) && !(index == 0 && lane == node_lane) {
                // A line that starts here, for a parent no line reached yet.
                self.colours[lane] = ref_colour(parent);
            }
            parent_lanes.push(lane);
        }
        let outgoing = self.occupied();
        let colours_out = self.colours.clone();

        let lanes = incoming
            .iter()
            .chain(joins.iter())
            .chain(outgoing.iter())
            .chain(parent_lanes.iter())
            .copied()
            .max()
            .map_or(1, |lane| lane + 1)
            .max(node_lane + 1);
        // Drop lanes that only held this row's own line so the occupancy never
        // grows with the number of rows read.
        self.trim();

        GraphRow {
            lanes,
            node_lane,
            incoming,
            joins,
            parent_lanes,
            colours_in,
            colours_out,
            node_colour,
        }
    }

    /// Record a row that stands on the commit `on` without being one, such as
    /// what a checkout has not committed: the next row down, with one edge to
    /// `on` and nothing above it. `id` names the row and `refs` are the
    /// branches `on` carries, whose colour the row takes.
    ///
    /// On the trunk's commit it takes the lane held for it, so the line the
    /// reader stands on starts at what they have not committed. Anywhere else
    /// it has a lane of its own: in a line that is already drawn it would read
    /// as the parent of the commit above.
    pub fn push_standing(&mut self, id: &str, on: &str, refs: &[&str]) -> GraphRow {
        if self.trunk_held
            && self
                .lanes
                .first()
                .is_some_and(|held| held.as_deref() == Some(on))
        {
            self.lanes[0] = Some(id.to_owned());
        }
        self.push_refs(id, &[on.to_owned()], refs)
    }

    fn colour_of(&self, lane: usize) -> usize {
        self.colours.get(lane).copied().unwrap_or(0)
    }

    /// The lanes that currently carry a line; a held trunk lane carries none.
    fn occupied(&self) -> Vec<usize> {
        self.lanes
            .iter()
            .enumerate()
            .filter(|(lane, expected)| expected.is_some() && !(self.trunk_held && *lane == 0))
            .map(|(lane, _)| lane)
            .collect()
    }

    /// The lowest lane nothing is waiting for, adding a lane when all are busy.
    fn free_lane(&mut self) -> usize {
        match self.lanes.iter().position(Option::is_none) {
            Some(lane) => lane,
            None => {
                self.lanes.push(None);
                self.lanes.len() - 1
            }
        }
    }

    fn occupy(&mut self, lane: usize, expected: Option<String>) {
        if lane >= self.lanes.len() {
            self.lanes.resize(lane + 1, None);
        }
        self.lanes[lane] = expected;
        if self.colours.len() < self.lanes.len() {
            self.colours.resize(self.lanes.len(), 0);
        }
    }

    /// Forget trailing lanes that no longer expect anything.
    fn trim(&mut self) {
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parents(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// A straight history draws one lane, and every commit continues it.
    #[test]
    fn a_linear_history_stays_in_one_lane() {
        let mut lanes = GraphLanes::new();
        let newest = lanes.push("c3", &parents(&["c2"]));
        assert_eq!(newest.lanes(), 1);
        assert_eq!(newest.node_lane(), 0);
        assert!(newest.joins().is_empty(), "the tip enters from nowhere");
        assert_eq!(newest.parent_lanes(), [0]);

        let middle = lanes.push("c2", &parents(&["c1"]));
        assert_eq!(middle.lanes(), 1);
        assert_eq!(middle.incoming(), [0], "the line enters from above");
        assert_eq!(middle.joins(), [0], "the line continues into the node");
        assert_eq!(middle.parent_lanes(), [0]);

        let root = lanes.push("c1", &parents(&[]));
        assert_eq!(root.joins(), [0]);
        assert!(
            root.parent_lanes().is_empty(),
            "a root commit has no edge below it"
        );
    }

    /// A merge keeps both parents, in order, on two lanes.
    #[test]
    fn a_merge_opens_a_second_lane_for_its_other_parent() {
        let mut lanes = GraphLanes::new();
        let merge = lanes.push("m", &parents(&["a1", "b1"]));
        assert_eq!(merge.lanes(), 2);
        assert_eq!(merge.node_lane(), 0);
        assert_eq!(
            merge.parent_lanes(),
            [0, 1],
            "the first parent continues the node's lane, the second opens one"
        );

        let side = lanes.push("a1", &parents(&["r"]));
        assert_eq!(side.joins(), [0]);
        assert_eq!(side.parent_lanes(), [0]);
        assert_eq!(
            side.incoming(),
            [0, 1],
            "the merge parent's lane enters and leaves this row untouched"
        );
        let other = lanes.push("b1", &parents(&["r"]));
        assert_eq!(other.node_lane(), 1, "the other parent keeps its lane");
        assert_eq!(other.lanes(), 2);
        assert_eq!(
            other.parent_lanes(),
            [0],
            "both sides draw one line down to the commit they share"
        );

        // The shared commit is reached from the lane that kept the edge.
        let shared = lanes.push("r", &parents(&[]));
        assert_eq!(shared.lanes(), 1, "the merge's second lane is spent");
        assert_eq!(shared.joins(), [0]);
    }

    /// Two branches from one commit: the second tip takes its own lane and both
    /// lines converge on the commit they share.
    #[test]
    fn a_second_tip_takes_a_lane_of_its_own() {
        let mut lanes = GraphLanes::new();
        let first = lanes.push("a1", &parents(&["r"]));
        assert_eq!(first.node_lane(), 0);
        let second = lanes.push("b1", &parents(&["r"]));
        assert_eq!(second.node_lane(), 1, "the other tip is beside the first");
        assert_eq!(second.lanes(), 2);
        assert_eq!(
            second.incoming(),
            [0],
            "the first branch's line enters this row"
        );
        assert!(
            second.joins().is_empty(),
            "the other tip's row is not on that line"
        );
        assert_eq!(second.parent_lanes(), [0]);
        let root = lanes.push("r", &parents(&[]));
        assert_eq!(root.lanes(), 1);
    }

    /// An independent history re-uses a lane that has become free, so reading
    /// unrelated history does not widen the graph forever.
    #[test]
    fn a_free_lane_is_reused_by_a_later_tip() {
        let mut lanes = GraphLanes::new();
        let first = lanes.push("finished", &parents(&[]));
        assert_eq!(first.node_lane(), 0);
        let next = lanes.push("unrelated", &parents(&[]));
        assert_eq!(next.node_lane(), 0, "the freed lane is re-used");
        assert_eq!(next.lanes(), 1);
    }

    /// A branch newer than the checkout sits to the right of the trunk, and
    /// the trunk's line starts at its own commit, not at the top of the list.
    #[test]
    fn the_trunk_keeps_the_leftmost_lane_under_newer_branches() {
        let mut lanes = GraphLanes::with_trunk("main");
        let newer = lanes.push("topic", &parents(&["base"]));
        assert_eq!(newer.node_lane(), 1, "the held lane is not free");
        assert!(newer.incoming().is_empty(), "the held lane draws nothing");

        let trunk = lanes.push("main", &parents(&["base"]));
        assert_eq!(trunk.node_lane(), 0, "the trunk's commit takes its lane");
        assert!(
            trunk.joins().is_empty(),
            "no line comes down to the trunk's own commit"
        );
        assert_eq!(trunk.incoming(), [1], "only the newer branch passes by");
        assert_eq!(trunk.parent_lanes(), [0]);

        let base = lanes.push("base", &parents(&[]));
        assert_eq!(base.node_lane(), 0);
        assert_eq!(base.joins(), [0, 1], "the branch joins the trunk");
        assert_eq!(base.lanes(), 2);
    }

    /// A branch built on top of the checkout joins the trunk's commit from the
    /// side, and the trunk's commit stays in the leftmost lane.
    #[test]
    fn a_branch_on_top_of_the_trunk_joins_it_from_the_side() {
        let mut lanes = GraphLanes::with_trunk("main");
        let above = lanes.push("ahead", &parents(&["main"]));
        assert_eq!(above.node_lane(), 1);
        assert_eq!(above.parent_lanes(), [0], "it leads to the held lane");
        let trunk = lanes.push("main", &parents(&[]));
        assert_eq!(trunk.node_lane(), 0);
        assert_eq!(trunk.incoming(), [0]);
        assert_eq!(trunk.joins(), [0], "the line from above reaches it");
    }

    /// Paging changes nothing: the rows of a history read in two pages are the
    /// rows of the same history read at once.
    #[test]
    fn a_row_standing_on_the_trunk_continues_its_line_upwards() {
        let mut lanes = GraphLanes::with_trunk("main");
        let standing = lanes.push_standing("uncommitted", "main", &[]);
        let main = lanes.push("main", &parents(&["base"]));
        assert_eq!(standing.node_lane(), 0);
        assert!(standing.joins().is_empty(), "nothing is above it");
        assert_eq!(standing.parent_lanes(), [0]);
        assert_eq!(main.joins(), [0], "one line runs down to the commit");
        assert_eq!(main.lanes(), 1);
        assert_eq!(main.node_colour(), standing.node_colour());
    }

    #[test]
    fn a_row_standing_on_a_commit_with_children_has_a_lane_of_its_own() {
        let mut lanes = GraphLanes::new();
        lanes.push("child", &parents(&["base"]));
        let standing = lanes.push_standing("uncommitted", "base", &[]);
        let base = lanes.push("base", &[]);
        assert_eq!(standing.node_lane(), 1);
        assert_eq!(standing.incoming(), [0], "the child's line passes by");
        assert!(standing.joins().is_empty());
        assert_eq!(base.node_lane(), 0);
    }

    #[test]
    fn the_rows_do_not_depend_on_where_a_page_ends() {
        let history = [
            ("m", parents(&["a1", "b1"])),
            ("a1", parents(&["r"])),
            ("b1", parents(&["r"])),
            ("r", parents(&[])),
            ("other", parents(&["r2"])),
            ("r2", parents(&[])),
        ];
        let mut whole = GraphLanes::new();
        let expected: Vec<GraphRow> = history
            .iter()
            .map(|(oid, parents)| whole.push(oid, parents))
            .collect();

        for boundary in 1..history.len() {
            let mut carried = GraphLanes::new();
            let mut rows = Vec::new();
            for (oid, parents) in &history[..boundary] {
                rows.push(carried.push(oid, parents));
            }
            for (oid, parents) in &history[boundary..] {
                rows.push(carried.push(oid, parents));
            }
            assert_eq!(rows, expected, "a page boundary at {boundary} is invisible");
        }
    }

    /// A branch's colour comes from its ref name, not from the lane it was
    /// given, so reading the same refs in another order paints them the same.
    #[test]
    fn a_branch_keeps_its_colour_whatever_order_the_tips_are_walked_in() {
        let a = "refs/heads/agent/parser";
        let b = "refs/heads/agent/lexer";
        let mut forward = GraphLanes::new();
        let first = forward.push_refs("a1", &parents(&["r"]), &[a]);
        let second = forward.push_refs("b1", &parents(&["r"]), &[b]);
        let mut backward = GraphLanes::new();
        let first_back = backward.push_refs("b1", &parents(&["r"]), &[b]);
        let second_back = backward.push_refs("a1", &parents(&["r"]), &[a]);

        assert_ne!(first.node_lane(), second_back.node_lane());
        assert_eq!(first.node_colour(), second_back.node_colour());
        assert_eq!(second.node_colour(), first_back.node_colour());
        assert_eq!(first.node_colour(), ref_colour(a));
        assert_eq!(second.node_colour(), ref_colour(b));
    }

    /// A branch and its remote-tracking twin are one branch to the eye.
    #[test]
    fn a_remote_twin_has_the_colour_of_its_local_branch() {
        assert_eq!(
            ref_colour("refs/heads/feature/x"),
            ref_colour("refs/remotes/origin/feature/x")
        );
    }

    /// A line keeps its colour down the list, through commits that carry other
    /// refs, and a merging branch's edge keeps the colour it was drawn in.
    #[test]
    fn a_line_keeps_the_colour_it_started_with() {
        let mut lanes = GraphLanes::new();
        let tip = lanes.push_refs("t", &parents(&["m"]), &["refs/heads/topic"]);
        let middle = lanes.push_refs("m", &parents(&["r"]), &["refs/heads/other"]);
        let root = lanes.push_refs("r", &parents(&[]), &[]);
        assert_eq!(tip.colour_out(0), ref_colour("refs/heads/topic"));
        assert_eq!(middle.colour_in(0), tip.node_colour());
        assert_eq!(middle.node_colour(), tip.node_colour());
        assert_eq!(root.node_colour(), tip.node_colour());
    }

    /// Two branches naming one commit: the one line the row draws takes one
    /// name's colour, while each name keeps a colour of its own, so the pills
    /// the row draws beside it are told apart.
    #[test]
    fn two_branches_on_one_commit_keep_a_colour_each() {
        let (alpha, beta) = ("refs/heads/alpha", "refs/heads/beta");
        let mut lanes = GraphLanes::new();
        let row = lanes.push_refs("c", &parents(&["r"]), &[alpha, beta]);
        assert_eq!(
            row.node_colour(),
            ref_colour(alpha),
            "the one line takes one of the names' colours"
        );
        assert_ne!(
            ref_colour(alpha),
            ref_colour(beta),
            "the other branch's pill is a colour of its own"
        );
    }

    /// A named tip another branch's line runs into: the line keeps the colour
    /// of the commit that reached it, so the named tip does not repaint it, and
    /// the named ref's own colour is the same whether or not that child is
    /// read.
    #[test]
    fn a_named_tip_keeps_the_colour_of_the_line_that_reaches_it() {
        let (child, named) = ("refs/heads/child", "refs/heads/named");
        let mut lanes = GraphLanes::new();
        lanes.push_refs("c", &parents(&["tip"]), &[child]);
        let reached = lanes.push_refs("tip", &parents(&["r"]), &[named]);
        assert_eq!(
            reached.node_colour(),
            ref_colour(child),
            "the line from above keeps its colour through the named tip"
        );
        assert!(reached.joins().contains(&reached.node_lane()));

        // The same tip with the child hidden starts its own line, and the
        // branch's colour is still the one its name hashes to.
        let mut alone = GraphLanes::new();
        let tip = alone.push_refs("tip", &parents(&["r"]), &[named]);
        assert!(tip.joins().is_empty(), "nothing reaches it now");
        assert_eq!(tip.node_colour(), ref_colour(named));
        assert_ne!(
            ref_colour(named),
            ref_colour(child),
            "the name keeps one colour either way"
        );
    }
}
