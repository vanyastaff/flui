//! `RenderSliverOffstage` — single-child sliver that can hide its
//! subtree entirely (zero geometry, skipped paint, no hit-testing).
//! The child is still laid out, but when offstage its
//! geometry — including any `scroll_offset_correction` it produced — is
//! discarded: `SliverGeometry::ZERO` is reported to the viewport
//! unconditionally, so an offstage sliver reports zero and never forwards a
//! child scroll correction to the viewport.
//!
//! # Design notes
//!
//! * The `offstage` flag is a typed `bool` boundary; no `Visibility`
//!   enum overload. The setter returns the exact pipeline impact.
//!   `mark_needs_layout` short-circuit.
//! * Only an onstage child can propagate scroll-offset correction.
//!   Offstage children retain layout but contribute neither viewport
//!   geometry nor accessibility content.

use flui_foundation::Single;

use flui_rendering::{
    constraints::SliverGeometry,
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::RenderSliver,
};

use super::pass_through;

// ============================================================================
// RenderSliverOffstage
// ============================================================================

/// A sliver render object that, when `offstage` is `true`, collapses
/// its reported geometry to [`SliverGeometry::ZERO`], skips painting,
/// and is unreachable by hit-testing.
///
/// When `offstage` is `false`, it behaves as a transparent
/// single-child proxy: child receives the parent's
/// [`flui_rendering::constraints::SliverConstraints`] and its geometry becomes the parent's
/// geometry.
#[derive(Debug, Clone)]
pub struct RenderSliverOffstage {
    /// When `true`, this sliver reports zero geometry and is hidden.
    offstage: bool,
}

impl RenderSliverOffstage {
    /// Creates an offstage sliver render object with the given flag.
    #[must_use]
    pub const fn new(offstage: bool) -> Self {
        Self { offstage }
    }

    /// Creates an offstage sliver render object that is currently hidden.
    #[must_use]
    pub const fn hidden() -> Self {
        Self::new(true)
    }

    /// Creates an offstage sliver render object that is currently visible.
    #[must_use]
    pub const fn visible() -> Self {
        Self::new(false)
    }

    /// Returns whether the subtree is currently offstage (hidden).
    #[inline]
    pub const fn offstage(&self) -> bool {
        self.offstage
    }

    /// Updates the `offstage` flag and reports layout plus semantics when changed.
    pub fn set_offstage(&mut self, offstage: bool) -> flui_rendering::RenderUpdateImpact {
        if self.offstage == offstage {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.offstage = offstage;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl Default for RenderSliverOffstage {
    /// Defaults to hidden (`offstage = true`).
    fn default() -> Self {
        Self::hidden()
    }
}

impl flui_foundation::inspect::Inspect for RenderSliverOffstage {
    fn kind(&self) -> &'static str {
        "RenderSliverOffstage"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("offstage", &self.offstage).default(&false);
    }
}

impl RenderSliver for RenderSliverOffstage {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn excludes_semantics_subtree(&self) -> bool {
        self.offstage
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let geometry = pass_through::lay_out_child(ctx, constraints)?;
        if self.offstage {
            // The child is still laid out, but when offstage the geometry is
            // zero *unconditionally* — a hidden sliver must not forward the
            // child's scroll_offset_correction to the viewport.
            return Ok(SliverGeometry::ZERO);
        }
        Ok(geometry)
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        if self.offstage {
            // Unreachable while hidden.
            return false;
        }

        // Forward the current position to the child unchanged, not through
        // `pass_through::hit_test_child`, which has the walk derive the child's
        // position from its paint offset and, in a reversed axis, from both
        // paint extents, so it can differ from this one by a rounding. The
        // child is never positioned, so its offset stays zero, which the walk
        // asserts for a forwarded position.
        let position = ctx.main_axis_position();
        ctx.hit_test_child(0, position)
    }
}

// ============================================================================
// Tests
// ============================================================================
