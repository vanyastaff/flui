//! Shared heap-allocation meters for single-child Box and Sliver layout passes.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::testing::heap::HeapCounts;
use flui_foundation::{Single, Variable};

use crate::RenderResult;
use crate::constraints::{BoxConstraints, SliverGeometry};
use crate::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxLayoutContext, PaintContext, SliverLayoutContext,
};
use crate::parent_data::{BoxParentData, SliverPhysicalParentData};
use crate::traits::{RenderBox, RenderSliver, TextBaseline};

/// Single-child `RenderBox` wrapper that records the [`HeapCounts`] delta of
/// its child's `perform_layout`, `compute_dry_layout`, and
/// `compute_dry_baseline` calls.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct BoxLayoutHeapMeter {
    /// Heap counts observed during the most recent `layout_child` call.
    pub layout: Rc<Cell<HeapCounts>>,
    /// Heap counts observed during the most recent `child_dry_layout` call.
    pub dry_layout: Rc<Cell<HeapCounts>>,
    /// Heap counts observed during the most recent `child_dry_baseline` call.
    pub dry_baseline: Rc<Cell<HeapCounts>>,
}

impl Inspect for BoxLayoutHeapMeter {
    fn kind(&self) -> &'static str {
        "BoxLayoutHeapMeter"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for BoxLayoutHeapMeter {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let constraints = *ctx.constraints();
        let before = HeapCounts::now();
        let res = ctx.layout_child(0, constraints);
        self.layout.set(HeapCounts::now().since(before));
        let size = res?;
        ctx.position_child(0, Offset::ZERO);
        Ok(size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let before = HeapCounts::now();
        let res = ctx.child_dry_layout(0, constraints);
        self.dry_layout.set(HeapCounts::now().since(before));
        res
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let before = HeapCounts::now();
        let res = ctx.child_dry_baseline(0, constraints, baseline);
        self.dry_baseline.set(HeapCounts::now().since(before));
        res
    }
}

/// Single-child `RenderSliver` wrapper that records the [`HeapCounts`] delta of
/// its child's `perform_layout` call.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct SliverLayoutHeapMeter {
    /// Heap counts observed during the most recent `layout_child` call.
    pub last_layout: Rc<Cell<HeapCounts>>,
}

impl Inspect for SliverLayoutHeapMeter {
    fn kind(&self) -> &'static str {
        "SliverLayoutHeapMeter"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for SliverLayoutHeapMeter {
    type Arity = Variable;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let before = HeapCounts::now();
        let res = ctx.layout_child(0, constraints);
        self.last_layout.set(HeapCounts::now().since(before));
        res
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.paint_children();
    }
}
