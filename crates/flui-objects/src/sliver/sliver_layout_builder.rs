//! [`RenderSliverLayoutBuilder`]: the render half of the sliver
//! build-during-layout seam (ADR-0017).
//!
//! A pass-through sliver (`sliver/pass_through.rs`) that, on every layout
//! pass, publishes the [`SliverConstraints`] it was given into its shared
//! [`SliverConstraintsCell`], then lays its child out under those same
//! constraints and reports the child's geometry as its own, a scroll-offset
//! correction included. Without a child (the first pass of a freshly mounted
//! builder, before its builder has run) its geometry is
//! [`SliverGeometry::ZERO`].
//!
//! It performs no build. The cell's edge-triggered `needs_build` is read
//! between layout passes by `BuildOwner::service_layout_builders`, which
//! rebuilds the element and marks this node for layout again, so the built
//! child is laid out and painted in the frame the builder ran. The public
//! widget is `SliverLayoutBuilder` in `flui-view`, re-exported by
//! `flui-widgets`.

use std::rc::Rc;

use flui_foundation::Single;

use flui_rendering::{
    constraints::{SliverConstraints, SliverGeometry},
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::RenderSliver,
};

use super::pass_through;
use crate::layout::{SliverBuildInput, SliverConstraintsCell};

/// A single-child sliver that publishes its incoming constraints for the
/// element layer to build against, and takes its child's geometry.
///
/// Holds the `Rc<SliverConstraintsCell>` its element registered under the
/// same `RenderId` (`BuildOwner::layout_builder_registry`). The cell is the
/// only channel between them; this object never touches the element tree.
#[derive(Debug, Clone)]
pub struct RenderSliverLayoutBuilder {
    /// Shared with the element registered under this node's `RenderId`.
    cell: Rc<SliverConstraintsCell>,
}

impl RenderSliverLayoutBuilder {
    /// Creates a render object publishing into `cell`.
    ///
    /// The element owning this render object must hold the same `Rc` and
    /// register it against this node's `RenderId`, or nothing reads what
    /// this object publishes.
    #[must_use]
    pub fn new(cell: Rc<SliverConstraintsCell>) -> Self {
        Self { cell }
    }

    /// The cell this object publishes into: the element reads it back after
    /// mounting, and harness rows observe what a pass published.
    #[must_use]
    pub fn cell(&self) -> &Rc<SliverConstraintsCell> {
        &self.cell
    }
}

impl flui_foundation::inspect::Inspect for RenderSliverLayoutBuilder {
    fn kind(&self) -> &'static str {
        "RenderSliverLayoutBuilder"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let input = match self.cell.input() {
            SliverBuildInput::Dimensions => "dimensions",
            SliverBuildInput::Constraints => "constraints",
        };
        out.field("input", input);
    }
}

impl RenderSliver for RenderSliverLayoutBuilder {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let dimensions = self.cell.dimensions();
        let unit = flui_foundation::inspect::Unit::LogicalPx;
        // Absent before the first layout.
        out.field(
            "published_cross_axis_extent",
            &dimensions.map(|d| d.cross_axis_extent),
        )
        .unit(unit);
        out.field(
            "published_viewport_main_axis_extent",
            &dimensions.map(|d| d.viewport_main_axis_extent),
        )
        .unit(unit);
        out.field("needs_build", &self.cell.needs_build());
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints: SliverConstraints = *ctx.constraints();
        // Published before the child is laid out, and raised only when what
        // the builder is built from changed, so a pass that changes nothing
        // leaves the cell clean and the layout<->build fixpoint terminates.
        self.cell.publish(constraints);
        if ctx.child_count() == 0 && self.cell.needs_build() {
            ctx.note_provisional_layout();
        }
        pass_through::lay_out_child(ctx, constraints)
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        pass_through::hit_test_child(ctx)
    }
}
