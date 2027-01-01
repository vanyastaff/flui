//! Work a pipeline does that only a test reads: the render objects it takes into its tree, the
//! nodes its hit tests walk, the children's rects their searches read and the children its paints
//! look at, as totals since the
//! owner was made.
//!
//! [`PipelineCounters`](crate::pipeline::PipelineCounters) counts the phases of a frame in
//! every build. These totals are test support: they exist only under the `testing` feature, so a
//! build without it carries neither the fields nor the bumps. They live in this module, which
//! a build without `testing` never parses, so such a build records no name of theirs either:
//! rustc keeps the names of the items a `cfg` strips in a crate's metadata, for its "configured
//! out" hint. A harness reads them on both sides of what it measures and takes the difference,
//! as it does the counters.

use std::cell::Cell;

use crate::pipeline::PipelineOwner;

/// What a pipeline has inserted, hit-tested and read of its scenes since it was made, read by
/// [`PipelineOwner::probes`]: two readings bracket the work between them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PipelineProbes {
    /// Render objects inserted into the owner's tree, through any of its insertion paths.
    pub render_objects_created: u64,
    /// Render nodes a hit test entered, box and sliver alike: the walk of an input's delivery,
    /// of a resting pointer's hover check after a frame, and of a hit-slop retry each count the
    /// nodes they enter.
    pub hit_test_nodes_visited: u64,
    /// Reads of a child's laid-out rect by a parent's search while hit-testing
    /// ([`BoxHitTestContext::hit_test_children_in_sequence`](crate::context::BoxHitTestContext::hit_test_children_in_sequence),
    /// ADR-0440), a rect read twice counting twice. A search makes O(log n) of them. The node
    /// count cannot show this: a search that read every rect would still enter only the child
    /// under the position.
    pub hit_test_child_rects_read: u64,
    /// Readings of a watched leader in an applied scene
    /// ([`LeaderWatch`](crate::pipeline::LeaderWatch)), one a watch: those of the leaders under
    /// what the scene changed or whose chain does not tell their place, and every one where the
    /// ratio or the window is another. The watches are the cell's, so an owner put into a cell in
    /// place of another counts on from its total.
    pub leaders_read: u64,
    /// Followers whose place in an applied scene was resolved for hit tests: those its patch moved
    /// and those of the boundaries painted, and every one where the scene before was not read.
    pub followers_read: u64,
    /// Children a paint walk came to one by one, whatever it did with them. Those a paint steps over by
    /// blocks (ADR-0490 §5) are not among them, and no other count tells the two apart.
    pub children_looked_at: u64,
    /// Parts of a boundary that changed and were painted alone, their chunks put in the place of the
    /// ones before (ADR-0642).
    pub parts_painted_in_place: u64,
    /// Parts painted alone that the walk of the whole boundary took over, where another part or they
    /// themselves kept it from being patched.
    pub parts_taken_over: u64,
    /// Those of [`Self::parts_taken_over`] whose paint did not come to each change in them.
    pub parts_taken_over_with_a_change_left: u64,
}

impl PipelineProbes {
    /// The work done between `before` and this reading, each figure saturating at zero.
    #[must_use]
    pub fn since(self, before: Self) -> Self {
        Self {
            render_objects_created: self
                .render_objects_created
                .saturating_sub(before.render_objects_created),
            hit_test_nodes_visited: self
                .hit_test_nodes_visited
                .saturating_sub(before.hit_test_nodes_visited),
            hit_test_child_rects_read: self
                .hit_test_child_rects_read
                .saturating_sub(before.hit_test_child_rects_read),
            leaders_read: self.leaders_read.saturating_sub(before.leaders_read),
            followers_read: self.followers_read.saturating_sub(before.followers_read),
            children_looked_at: self
                .children_looked_at
                .saturating_sub(before.children_looked_at),
            parts_painted_in_place: self
                .parts_painted_in_place
                .saturating_sub(before.parts_painted_in_place),
            parts_taken_over: self
                .parts_taken_over
                .saturating_sub(before.parts_taken_over),
            parts_taken_over_with_a_change_left: self
                .parts_taken_over_with_a_change_left
                .saturating_sub(before.parts_taken_over_with_a_change_left),
        }
    }
}

/// The owner's running totals behind [`PipelineProbes`]. A hit test walks through `&self`,
/// so each total is a `Cell`.
#[derive(Debug, Default)]
pub(crate) struct ProbeTotals {
    render_objects_created: Cell<u64>,
    hit_test_nodes_visited: Cell<u64>,
    hit_test_child_rects_read: Cell<u64>,
    children_looked_at: Cell<u64>,
    parts_painted_in_place: Cell<u64>,
    parts_taken_over: Cell<u64>,
    parts_taken_over_with_a_change_left: Cell<u64>,
}

impl ProbeTotals {
    /// A render object entered the owner's tree.
    pub(crate) fn render_object_created(&self) {
        bump(&self.render_objects_created);
    }

    /// A hit test entered a render node.
    pub(crate) fn hit_test_node_visited(&self) {
        bump(&self.hit_test_nodes_visited);
    }

    /// A parent's hit-test search read one child's laid-out rect.
    pub(crate) fn hit_test_child_rect_read(&self) {
        bump(&self.hit_test_child_rects_read);
    }

    /// A paint walk came to one child of a parent.
    pub(crate) fn child_looked_at(&self) {
        bump(&self.children_looked_at);
    }

    /// A part of a boundary was painted alone.
    pub(crate) fn part_painted_in_place(&self) {
        bump(&self.parts_painted_in_place);
    }

    /// A walk took over a part painted alone, in which a change may be left that its paint did not
    /// come to.
    pub(crate) fn part_taken_over(&self, is_change_left: bool) {
        bump(&self.parts_taken_over);
        if is_change_left {
            bump(&self.parts_taken_over_with_a_change_left);
        }
    }

    fn read(&self, leaders: &LeaderWatchTotals, followers_read: u64) -> PipelineProbes {
        PipelineProbes {
            render_objects_created: self.render_objects_created.get(),
            hit_test_nodes_visited: self.hit_test_nodes_visited.get(),
            hit_test_child_rects_read: self.hit_test_child_rects_read.get(),
            leaders_read: leaders.leaders_read.get(),
            followers_read,
            children_looked_at: self.children_looked_at.get(),
            parts_painted_in_place: self.parts_painted_in_place.get(),
            parts_taken_over: self.parts_taken_over.get(),
            parts_taken_over_with_a_change_left: self.parts_taken_over_with_a_change_left.get(),
        }
    }
}

/// The running total of a pipeline's leader watches, which an owner replaced in its cell
/// keeps.
#[derive(Debug, Default)]
pub(crate) struct LeaderWatchTotals {
    leaders_read: Cell<u64>,
}

impl LeaderWatchTotals {
    /// A watch read its leader.
    pub(crate) fn leader_read(&self) {
        bump(&self.leaders_read);
    }
}

fn bump(total: &Cell<u64>) {
    total.set(total.get().saturating_add(1));
}

impl PipelineOwner {
    /// What this owner has inserted, hit-tested and read of its scenes since it was made; see [`PipelineProbes`].
    #[must_use]
    pub fn probes(&self) -> PipelineProbes {
        self.probes.read(
            &self.leader_watches.probes,
            self.follower_places.followers_read,
        )
    }
}
