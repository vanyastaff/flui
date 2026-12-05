//! Work a pipeline does that only a test reads: the render objects it takes into its tree and
//! the nodes its hit tests walk, as totals since the owner was made.
//!
//! [`PipelineCounters`](crate::pipeline::PipelineCounters) counts the four phases of a frame in
//! every build. These totals are test support: they exist only under the `testing` feature, so a
//! build without it carries neither the fields nor the bumps. They live in this module, which
//! a build without `testing` never parses, so such a build records no name of theirs either:
//! rustc keeps the names of the items a `cfg` strips in a crate's metadata, for its "configured
//! out" hint. A harness reads them on both sides of what it measures and takes the difference,
//! as it does the counters.

use std::cell::Cell;

use crate::pipeline::PipelineOwner;

/// What a pipeline has inserted and hit-tested since it was made, read by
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
        }
    }
}

/// The owner's running totals behind [`PipelineProbes`]. A hit test walks through `&self`,
/// so each total is a `Cell`.
#[derive(Debug, Default)]
pub(crate) struct ProbeTotals {
    render_objects_created: Cell<u64>,
    hit_test_nodes_visited: Cell<u64>,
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

    fn read(&self) -> PipelineProbes {
        PipelineProbes {
            render_objects_created: self.render_objects_created.get(),
            hit_test_nodes_visited: self.hit_test_nodes_visited.get(),
        }
    }
}

fn bump(total: &Cell<u64>) {
    total.set(total.get().saturating_add(1));
}

impl PipelineOwner {
    /// What this owner has inserted and hit-tested since it was made; see [`PipelineProbes`].
    #[must_use]
    pub fn probes(&self) -> PipelineProbes {
        self.probes.read()
    }
}
