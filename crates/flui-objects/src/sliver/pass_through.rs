//! The two rules a sliver that passes layout through to its one child shares.
//!
//! A pass-through sliver (`Arity = Single`, `SliverPhysicalParentData`) reports
//! its child's geometry as its own and finds hits where the child was laid out,
//! so what it adds (a paint effect, a hit gate, semantics, a narrower cross
//! axis, a published identity) stays in its own file beside one copy of the
//! childless rule. `RenderSliverSemanticsAnnotations`,
//! `RenderSliverIgnorePointer`,
//! `RenderSliverAnimatedOpacity`, `RenderSliverConstrainedCrossAxis`, `RenderSliverClip`,
//! `RenderDecoratedSliver`,
//! `RenderSliverLayoutBuilder` and
//! `RenderSliverSubtreeAnchor` (in `proxy/`, so the rules are crate-visible)
//! call both from their `perform_layout` and `hit_test`. A pass-through sliver written as its
//! configuration takes them from `flui_rendering::layout::Through` instead (`RenderOpacity`).
//!
//! `RenderSliverOffstage` calls the layout rule only. Its hit test forwards the
//! position it was given to the child instead of calling [`hit_test_child`]:
//! the layout-offset walk derives the child's position from the child's paint
//! offset and, in a reversed axis, from both paint extents, which can differ
//! from the forwarded position by a rounding.

use flui_foundation::Single;
use flui_rendering::{
    RenderResult,
    constraints::{SliverConstraints, SliverGeometry},
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
};

/// Lays the child out under `child_constraints` and returns its geometry
/// unchanged, a scroll-offset correction included, or
/// [`SliverGeometry::ZERO`] when there is no child.
///
/// A sliver that gives its child other constraints than its own (a narrower
/// cross axis) passes them here and adjusts the returned geometry itself;
/// the child is not positioned.
pub(crate) fn lay_out_child(
    ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    child_constraints: SliverConstraints,
) -> RenderResult<SliverGeometry> {
    if ctx.child_count() == 0 {
        return Ok(SliverGeometry::ZERO);
    }
    ctx.layout_child(0, child_constraints)
}

/// Hit-tests the child at the offset its layout committed. Without a child
/// the walk finds nothing to visit and this is a miss. `RenderSliverOffstage`
/// does not call it (see the module documentation).
pub(crate) fn hit_test_child(
    ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
) -> bool {
    ctx.hit_test_child_at_layout_offset(0)
}
