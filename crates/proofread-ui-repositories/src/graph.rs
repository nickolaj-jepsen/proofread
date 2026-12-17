/// A line enters the row from above wherever `incoming` names a lane, reaches
/// the commit's node where `joins` does, and leaves from the node towards each
/// `parent_lanes` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    lanes: usize,
    node_lane: usize,
    incoming: Vec<usize>,
    joins: Vec<usize>,
    parent_lanes: Vec<usize>,
    colours_in: Vec<usize>,
    colours_out: Vec<usize>,
    node_colour: usize,
}

impl GraphRow {
    pub fn lanes(&self) -> usize {
        self.lanes
    }

    pub(crate) fn node_lane(&self) -> usize {
        self.node_lane
    }

    pub fn node_colour(&self) -> usize {
        self.node_colour
    }

    pub(crate) fn colour_in(&self, lane: usize) -> usize {
        self.colours_in.get(lane).copied().unwrap_or(0)
    }

    pub(crate) fn colour_out(&self, lane: usize) -> usize {
        self.colours_out.get(lane).copied().unwrap_or(0)
    }

    pub(crate) fn incoming(&self) -> &[usize] {
        &self.incoming
    }

    pub(crate) fn joins(&self) -> &[usize] {
        &self.joins
    }

    pub(crate) fn parent_lanes(&self) -> &[usize] {
        &self.parent_lanes
    }
}

#[derive(Clone, Debug, Default)]
pub struct GraphLanes {
    /// The commit each lane is waiting for, left to right.
    lanes: Vec<Option<String>>,
    /// Whether lane 0 is held for the trunk's commit, whose row is not read
    /// yet: the lane is not free, and no line is drawn in it.
    trunk_held: bool,
    colours: Vec<usize>,
}

pub fn ref_colour(name: &str) -> usize {
    let short = short_name(name);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in short.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash % proofread_theme::GRAPH_LANE_COLOURS as u64) as usize
}

fn short_name(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("refs/remotes/") {
        return rest.split_once('/').map_or(rest, |(_, branch)| branch);
    }
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/tags/"))
        .unwrap_or(name)
}

impl GraphLanes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_trunk(trunk: &str) -> Self {
        Self::with_trunk_ref(trunk, trunk)
    }

    pub fn with_trunk_ref(trunk: &str, reference: &str) -> Self {
        Self {
            lanes: vec![Some(trunk.to_owned())],
            trunk_held: true,
            colours: vec![ref_colour(reference)],
        }
    }

    pub fn push(&mut self, oid: &str, parents: &[String]) -> GraphRow {
        self.push_refs(oid, parents, &[])
    }

    pub fn push_refs(&mut self, oid: &str, parents: &[String], refs: &[&str]) -> GraphRow {
        let incoming = self.occupied();
        let colours_in = self.colours.clone();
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
        for lane in &joins {
            if *lane != node_lane {
                self.occupy(*lane, None);
            }
        }
        self.occupy(node_lane, None);
        // The held trunk lane was coloured when it was held.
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
        // parent.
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

    fn occupied(&self) -> Vec<usize> {
        self.lanes
            .iter()
            .enumerate()
            .filter(|(lane, expected)| expected.is_some() && !(self.trunk_held && *lane == 0))
            .map(|(lane, _)| lane)
            .collect()
    }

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

        let shared = lanes.push("r", &parents(&[]));
        assert_eq!(shared.lanes(), 1, "the merge's second lane is spent");
        assert_eq!(shared.joins(), [0]);
    }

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

    #[test]
    fn a_free_lane_is_reused_by_a_later_tip() {
        let mut lanes = GraphLanes::new();
        let first = lanes.push("finished", &parents(&[]));
        assert_eq!(first.node_lane(), 0);
        let next = lanes.push("unrelated", &parents(&[]));
        assert_eq!(next.node_lane(), 0, "the freed lane is re-used");
        assert_eq!(next.lanes(), 1);
    }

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

    #[test]
    fn a_remote_twin_has_the_colour_of_its_local_branch() {
        assert_eq!(
            ref_colour("refs/heads/feature/x"),
            ref_colour("refs/remotes/origin/feature/x")
        );
    }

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
