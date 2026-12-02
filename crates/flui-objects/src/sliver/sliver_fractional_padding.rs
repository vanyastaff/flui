//! [`RenderSliverFractionalPadding`] pads a sliver at both main-axis ends
//! by a fraction of the viewport's main-axis extent.
//!
//! The inset is computed in layout from
//! [`SliverConstraints::viewport_main_axis_extent`], so a resize changes it
//! with no rebuild. A page view whose pages are narrower than its viewport
//! pads its page sliver by `(1 − viewport_fraction) / 2` with it, which
//! centres its first and last page; a builder that rebuilds per resize would
//! do the same with a build-during-layout fixpoint under every page view.
//!
//! The layout is [`RenderSliverPadding`]'s for the resolved insets: each
//! pass resolves them from its constraints and runs that object's layout, and
//! the child-position hooks ask the same resolved padding, so the two cannot
//! disagree on the geometry or on where the child lies. A hit reaches the
//! child at the paint offset that layout placed it at.

use flui_foundation::Single;
use flui_foundation::geometry::{Axis, EdgeInsets};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::{
    RenderUpdateImpact,
    constraints::{SliverConstraints, SliverGeometry},
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    protocol::SliverProtocol,
    traits::{RenderObject, RenderSliver},
};

use super::RenderSliverPadding;

/// A padding fraction must be finite and nonnegative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a sliver padding fraction must be finite and nonnegative")]
pub struct InvalidSliverPaddingFraction;

fn validate_fraction(fraction: f64) -> Result<f64, InvalidSliverPaddingFraction> {
    if fraction.is_finite() && fraction >= 0.0 {
        Ok(fraction)
    } else {
        Err(InvalidSliverPaddingFraction)
    }
}

/// A single-child sliver that insets its child at both main-axis ends by
/// `fraction` of the viewport's main-axis extent.
///
/// A viewport whose main-axis extent is not finite (a shrink-wrapping one
/// under unbounded constraints) has no extent to take a fraction of, and the
/// child is not padded. Neither is it under a fraction so large that the two
/// insets together overflow.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderSliverFractionalPadding {
    fraction: f64,
}

impl RenderSliverFractionalPadding {
    /// Pads by `fraction` of the viewport's main-axis extent at each end.
    ///
    /// # Errors
    ///
    /// A fraction that is negative or not finite.
    pub fn try_new(fraction: f64) -> Result<Self, InvalidSliverPaddingFraction> {
        Ok(Self {
            fraction: validate_fraction(fraction)?,
        })
    }

    /// The fraction of the viewport's main-axis extent padded at each end.
    #[must_use]
    pub fn fraction(&self) -> f64 {
        self.fraction
    }

    /// Replaces the fraction, requesting layout when it changes.
    ///
    /// # Errors
    ///
    /// A fraction that is negative or not finite, which leaves the previous
    /// one in force.
    pub fn set_fraction(
        &mut self,
        fraction: f64,
    ) -> Result<RenderUpdateImpact, InvalidSliverPaddingFraction> {
        let fraction = validate_fraction(fraction)?;
        if self.fraction == fraction {
            return Ok(RenderUpdateImpact::NONE);
        }
        self.fraction = fraction;
        Ok(RenderUpdateImpact::LAYOUT)
    }

    /// The main-axis inset at each end under `constraints`, in logical
    /// pixels. A viewport's main-axis extent is nonnegative; an inset whose
    /// two ends together are not finite pads nothing: a viewport extent that
    /// is not finite, or a fraction so large that the product or the sum of
    /// the two ends overflows.
    fn inset(&self, constraints: &SliverConstraints) -> f64 {
        let inset = constraints.viewport_main_axis_extent * self.fraction;
        if (2.0 * inset).is_finite() {
            inset
        } else {
            0.0
        }
    }

    /// The padding these constraints resolve to.
    fn padding(&self, constraints: &SliverConstraints) -> RenderSliverPadding {
        let inset = self.inset(constraints);
        RenderSliverPadding::new(match constraints.axis() {
            Axis::Vertical => EdgeInsets::symmetric(inset, 0.0),
            Axis::Horizontal => EdgeInsets::symmetric(0.0, inset),
        })
    }
}

impl Inspect for RenderSliverFractionalPadding {
    fn kind(&self) -> &'static str {
        "RenderSliverFractionalPadding"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("fraction", &self.fraction);
    }
}

impl RenderSliver for RenderSliverFractionalPadding {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        self.padding(&constraints).perform_layout(ctx)
    }

    fn child_main_axis_position(
        &self,
        constraints: &SliverConstraints,
        child: &dyn RenderObject<SliverProtocol>,
    ) -> f64 {
        self.padding(constraints)
            .child_main_axis_position(constraints, child)
    }

    fn child_cross_axis_position(
        &self,
        constraints: &SliverConstraints,
        child: &dyn RenderObject<SliverProtocol>,
    ) -> f64 {
        self.padding(constraints)
            .child_cross_axis_position(constraints, child)
    }

    fn child_scroll_offset(
        &self,
        constraints: &SliverConstraints,
        child: &dyn RenderObject<SliverProtocol>,
    ) -> Option<f64> {
        self.padding(constraints)
            .child_scroll_offset(constraints, child)
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}
