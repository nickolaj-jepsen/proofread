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
pub(crate) struct GraphRow {
    lanes: usize,
    node_lane: usize,
    incoming: Vec<usize>,
    joins: Vec<usize>,
    parent_lanes: Vec<usize>,
}

impl GraphRow {
    /// How many lanes this row has to draw, left to right.
    pub(crate) fn lanes(&self) -> usize {
        self.lanes
    }

    /// The lane this commit's node sits in.
    pub(crate) fn node_lane(&self) -> usize {
        self.node_lane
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
pub(crate) struct GraphLanes {
    /// The commit each lane is waiting for, left to right.
    lanes: Vec<Option<String>>,
    /// Whether lane 0 is held for the trunk's commit, whose row is not read
    /// yet: the lane is not free, and no line is drawn in it.
    trunk_held: bool,
}

impl GraphLanes {
    /// An empty graph, before any row.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// An empty graph whose leftmost lane is held for `trunk`, the commit the
    /// checkout stands on, so its line is the left edge from its row down.
    pub(crate) fn with_trunk(trunk: &str) -> Self {
        Self {
            lanes: vec![Some(trunk.to_owned())],
            trunk_held: true,
        }
    }

    /// Record the next row down: the commit `oid` and the parents its edges lead
    /// to, first parent first.
    pub(crate) fn push(&mut self, oid: &str, parents: &[String]) -> GraphRow {
        let incoming = self.occupied();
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
            parent_lanes.push(lane);
        }
        let outgoing = self.occupied();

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
        }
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
}
