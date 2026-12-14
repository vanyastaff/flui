//! RenderSizedBox — a **leaf** sized primitive.
//!
//! # Relation to the `SizedBox` widget
//!
//! The widget-layer `SizedBox` (`flui-widgets/src/layout/sized_box.rs`) is a
//! single-child proxy where an unset axis is *pass-through* (`0..=∞`); it maps
//! to [`RenderConstrainedBox`](crate::RenderConstrainedBox) with tight
//! constraints.
//!
//! `RenderSizedBox` here is a **distinct childless (leaf) primitive**: an unset
//! axis (`None`) means **expand to the incoming `max`**, which is what makes
//! [`RenderSizedBox::expand`] (`new(None, None)`) fill its parent. This
//! `None → max` (fill) rule is intentional and load-bearing for `expand()`;
//! it is not a `None → collapse` rule.
//! [`RenderSizedBox::shrink`] is the explicit `(0, 0)` counterpart.

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;

use flui_rendering::{
    constraints::BoxConstraints, context::BoxLayoutContext, parent_data::BoxParentData,
    traits::RenderBox,
};

/// A render object that forces a specific size.
///
/// An axis left at `None` takes the incoming maximum on that axis, so
/// [`expand`](Self::expand) fills its parent.
///
/// # Example
///
/// ```
/// use flui_objects::RenderSizedBox;
///
/// // Fixed 100x100 box
/// let sized = RenderSizedBox::new(Some(100.0), Some(100.0));
/// assert_eq!((sized.width(), sized.height()), (Some(100.0), Some(100.0)));
///
/// // Fixed width, flexible height
/// let wide = RenderSizedBox::new(Some(200.0), None);
/// assert_eq!(wide.height(), None);
///
/// // Expand to fill available space
/// let expand = RenderSizedBox::expand();
/// assert_eq!((expand.width(), expand.height()), (None, None));
/// ```
#[derive(Debug, Clone)]
pub struct RenderSizedBox {
    /// Fixed width, or `None` to take the incoming maximum width.
    width: Option<f64>,
    /// Fixed height, or `None` to take the incoming maximum height.
    height: Option<f64>,
}

impl RenderSizedBox {
    /// Creates a sized box with optional fixed dimensions.
    pub fn new(width: Option<f64>, height: Option<f64>) -> Self {
        Self { width, height }
    }

    /// Updates the fixed dimensions.
    pub fn set_size(
        &mut self,
        width: Option<f64>,
        height: Option<f64>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.width == width && self.height == height {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.width = width;
        self.height = height;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Creates a sized box with fixed dimensions.
    pub fn fixed(width: f64, height: f64) -> Self {
        Self::new(Some(width), Some(height))
    }

    /// Creates a sized box that expands to fill available space.
    pub fn expand() -> Self {
        Self::new(None, None)
    }

    /// Creates a sized box that shrinks to zero.
    pub fn shrink() -> Self {
        Self::fixed(0.0, 0.0)
    }

    /// Creates a square sized box.
    pub fn square(dimension: f64) -> Self {
        Self::fixed(dimension, dimension)
    }

    /// Returns the fixed width, if any.
    pub fn width(&self) -> Option<f64> {
        self.width
    }

    /// Returns the fixed height, if any.
    pub fn height(&self) -> Option<f64> {
        self.height
    }

    fn resolved_size(&self, constraints: &BoxConstraints) -> Size {
        let width = self.width.map_or(constraints.max_width, |w| {
            w.clamp(constraints.min_width, constraints.max_width)
        });
        let height = self.height.map_or(constraints.max_height, |h| {
            h.clamp(constraints.min_height, constraints.max_height)
        });
        Size::new(width, height)
    }
}

impl flui_foundation::inspect::Inspect for RenderSizedBox {
    fn kind(&self) -> &'static str {
        "RenderSizedBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("width", &self.width)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        out.field("height", &self.height)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
    }
}
impl RenderBox for RenderSizedBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    /// The default `hit_test` misses outside the size before anything else,
    /// and the type has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn constraints_hold(
        &self,
        _cached_constraints: &BoxConstraints,
        cached_size: Size,
        incoming_constraints: &BoxConstraints,
    ) -> bool {
        self.resolved_size(incoming_constraints) == cached_size
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = ctx.constraints();

        // Use fixed dimension or constrain to max
        let width = self.width.map_or(constraints.max_width, |w| {
            w.clamp(constraints.min_width, constraints.max_width)
        });

        let height = self.height.map_or(constraints.max_height, |h| {
            h.clamp(constraints.min_height, constraints.max_height)
        });

        Ok(Size::new(width, height))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.width.unwrap_or(0.0))
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.width.unwrap_or(0.0))
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.height.unwrap_or(0.0))
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.height.unwrap_or(0.0))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.resolved_size(&constraints))
    }

    // paint() uses default no-op - SizedBox only affects layout
}
