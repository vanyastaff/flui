//! RenderOpacity - applies transparency to a single child.

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use crate::opacity_sample::OpacitySample;

use flui_rendering::{
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    traits::{PaintEffects, PaintOpacity, RenderBox},
};

/// A render object that applies transparency to its child.
///
/// The opacity value ranges from 0.0 (fully transparent) to 1.0 (fully opaque).
/// When opacity is 0.0, the child is completely invisible but still takes up
/// space and can receive hit tests.
///
/// # Performance
///
/// Opacity creates a compositing layer, which has some performance cost.
/// For animating opacity, consider using `RenderAnimatedOpacity` which can
/// optimize the case where opacity changes frequently.
///
/// # Example
///
/// ```
/// use flui_objects::RenderOpacity;
///
/// let opacity = RenderOpacity::new(0.5); // 50% transparent
/// assert_eq!(opacity.opacity(), 0.5);
/// ```
#[derive(Debug, Clone)]
pub struct RenderOpacity {
    /// Opacity value (0.0 = transparent, 1.0 = opaque).
    opacity: f64,
    /// Whether we have a child.
    has_child: bool,
    /// Whether the child's semantics are published at opacity `0.0` too.
    always_include_semantics: bool,
}

impl RenderOpacity {
    /// Creates a new opacity render object with the given opacity.
    ///
    /// # Arguments
    ///
    /// * `opacity` - Opacity value (0.0 = transparent, 1.0 = opaque). Values
    ///   outside [0.0, 1.0] are clamped.
    pub fn new(opacity: f64) -> Self {
        let clamped = PaintOpacity::new(opacity).alpha();
        Self {
            opacity: clamped,
            has_child: false,
            always_include_semantics: false,
        }
    }

    /// Creates a fully opaque render object (opacity = 1.0).
    pub fn opaque() -> Self {
        Self::new(1.0)
    }

    /// Creates a fully transparent render object (opacity = 0.0).
    pub fn transparent() -> Self {
        Self::new(0.0)
    }

    /// Returns the current opacity value.
    pub fn opacity(&self) -> f64 {
        self.opacity
    }

    /// Sets the opacity value.
    ///
    /// # Arguments
    ///
    /// * `opacity` - Opacity value (0.0 = transparent, 1.0 = opaque).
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
    /// Off by default: a fully transparent child is hidden from assistive
    /// technology as it is from sight. A fade that should stay reachable
    /// while invisible sets it.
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

impl Default for RenderOpacity {
    fn default() -> Self {
        Self::opaque()
    }
}

impl flui_foundation::inspect::Inspect for RenderOpacity {
    fn kind(&self) -> &'static str {
        "RenderOpacity"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("opacity", &self.opacity)
            .unit(flui_foundation::inspect::Unit::Fraction)
            .default(&1.0_f64);
        out.field("always_include_semantics", &self.always_include_semantics)
            .default(&false);
    }
}
impl RenderBox for RenderOpacity {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();

        if ctx.child_count() > 0 {
            self.has_child = true;

            // Layout child with same constraints
            ctx.layout_child(0, constraints)
        } else {
            self.has_child = false;
            // No child - take minimum size
            Ok(constraints.smallest())
        }
    }

    flui_rendering::forward_single_child_box_queries!();

    fn visits_child_for_semantics(&self, _child_slot: usize, _size: Size) -> bool {
        self.includes_child_semantics()
    }

    // paint() uses default no-op - opacity is applied via paint_effects()

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        // Invisible elements can still receive hit tests
        if !ctx.is_within_own_size() {
            return false;
        }

        if self.has_child {
            ctx.hit_test_child_at_offset(0, Offset::ZERO)
        } else {
            false
        }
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
