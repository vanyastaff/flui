//! `RenderSliverOpacity` — single-child sliver that applies a uniform
//! alpha to its inner sliver during compositing.
//!
//! Layout is a pure passthrough of the
//! parent's [`flui_rendering::constraints::SliverConstraints`] to the child; the alpha is consumed
//! by the compositor via the
//! [`flui_rendering::traits::RenderSliver::paint_effects`] override.
//!
//! # Design notes
//!
//! * `opacity` is normalized to a finite value in `[0, 1]` on construction
//!   and `set_opacity`, retaining fractional alpha for the compositor.
//! * The opacity setter reports the exact paint, layer and semantics
//!   impact of the alpha transition.

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect, Unit};

use crate::opacity_sample::OpacitySample;

use flui_rendering::{
    constraints::SliverGeometry,
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::{PaintEffects, PaintOpacity, RenderSliver},
};

use super::pass_through;

// ============================================================================
// RenderSliverOpacity
// ============================================================================

/// A sliver render object that applies transparency to its single
/// sliver child.
///
/// The `opacity` value ranges from `0.0` (fully transparent) to `1.0`
/// (fully opaque). The compositor reads it via the
/// [`flui_rendering::traits::RenderSliver::paint_effects`] override;
/// layout is a transparent passthrough.
///
/// # Performance
///
/// At `1.0` the child paints without a layer, and at `0.0` it does not paint.
#[derive(Debug, Clone)]
pub struct RenderSliverOpacity {
    /// Opacity in `[0.0, 1.0]`.
    opacity: f64,
    /// Whether the child's semantics are published at opacity `0.0` too.
    always_include_semantics: bool,
}

impl RenderSliverOpacity {
    /// Creates a sliver-opacity render object with the given opacity
    /// (clamped to `[0, 1]`).
    pub fn new(opacity: f64) -> Self {
        let clamped = PaintOpacity::new(opacity).alpha();
        Self {
            opacity: clamped,
            always_include_semantics: false,
        }
    }

    /// Creates a fully-opaque sliver-opacity render object
    /// (`opacity = 1.0`).
    #[must_use]
    pub fn opaque() -> Self {
        Self::new(1.0)
    }

    /// Creates a fully-transparent sliver-opacity render object
    /// (`opacity = 0.0`).
    #[must_use]
    pub fn transparent() -> Self {
        Self::new(0.0)
    }

    /// Returns the current opacity in `[0.0, 1.0]`.
    #[inline]
    pub fn opacity(&self) -> f64 {
        self.opacity
    }

    /// Updates the opacity (clamped to `[0, 1]`) and reports its exact pipeline
    /// impact.
    pub fn set_opacity(&mut self, opacity: f64) -> flui_rendering::RenderUpdateImpact {
        let clamped = PaintOpacity::new(opacity).alpha();
        if self.opacity == clamped {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let was_layered = OpacitySample::is_layered(self.opacity);
        let was_painted = self.opacity > 0.0;
        let old_includes_semantics = self.includes_child_semantics();
        self.opacity = clamped;
        // An alpha that stays between the ends lands only on the `OpacityLayer` this node pushes,
        // so the frame rebuilds that layer and replays the retained output of the enclosing
        // repaint boundary.
        let mut impact = flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE;
        // At 0 the subtree is not painted and at 1 it is painted without a layer. A step to or
        // from either changes what the frame holds, and there is no layer to patch on one side.
        if was_layered != OpacitySample::is_layered(clamped) || was_painted != (clamped > 0.0) {
            impact |= flui_rendering::RenderUpdateImpact::PAINT;
        }
        if old_includes_semantics != self.includes_child_semantics() {
            impact |= flui_rendering::RenderUpdateImpact::SEMANTICS;
        }
        impact
    }

    /// Whether the child's semantics are published at opacity `0.0` too.
    ///
    /// Off by default: a fully transparent sliver is hidden from assistive
    /// technology as it is from sight.
    #[inline]
    #[must_use]
    pub fn always_include_semantics(&self) -> bool {
        self.always_include_semantics
    }

    /// Sets whether the child's semantics are published at opacity `0.0`;
    /// a change that alters what is published republishes semantics.
    pub fn set_always_include_semantics(
        &mut self,
        value: bool,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.always_include_semantics == value {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let old_includes_semantics = self.includes_child_semantics();
        self.always_include_semantics = value;
        if old_includes_semantics == self.includes_child_semantics() {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Whether the child's semantics are visited: at a positive opacity, or
    /// at any opacity with [`always_include_semantics`](Self::always_include_semantics).
    fn includes_child_semantics(&self) -> bool {
        self.always_include_semantics || self.opacity > 0.0
    }
}

impl Default for RenderSliverOpacity {
    /// Defaults to fully-opaque.
    fn default() -> Self {
        Self::opaque()
    }
}

impl Inspect for RenderSliverOpacity {
    fn kind(&self) -> &'static str {
        "RenderSliverOpacity"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("opacity", &self.opacity)
            .unit(Unit::Fraction)
            .default(&1.0_f64);
        out.field("always_include_semantics", &self.always_include_semantics)
            .default(&false);
    }
}

impl RenderSliver for RenderSliverOpacity {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn visits_child_for_semantics(&self, _child_slot: usize, _size: Size) -> bool {
        self.includes_child_semantics()
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        // Opacity does not affect layout.
        let constraints = *ctx.constraints();
        pass_through::lay_out_child(ctx, constraints)
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        // Transparent — fully-transparent slivers still hit-test (hit-testing
        // is not gated on alpha, leaving that to `RenderSliverIgnorePointer`).
        // The opacity object adds no extra hit area.
        pass_through::hit_test_child(ctx)
    }

    fn paint_effects(&self, _size: Size) -> PaintEffects {
        if OpacitySample::is_layered(self.opacity) {
            PaintEffects::NONE.with_opacity(PaintOpacity::new(self.opacity))
        } else {
            PaintEffects::NONE
        }
    }

    fn skip_paint(&self) -> bool {
        self.opacity == 0.0
    }
}

// ============================================================================
// Tests
// ============================================================================
