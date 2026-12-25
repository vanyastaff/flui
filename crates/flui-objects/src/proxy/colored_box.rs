//! RenderColoredBox - a simple colored rectangle.

use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;

use flui_rendering::{
    constraints::BoxConstraints, context::BoxLayoutContext, parent_data::BoxParentData,
    traits::RenderBox,
};

/// A render object that paints a colored rectangle.
#[derive(Debug, Clone)]
pub struct RenderColoredBox {
    color: [f32; 4],
    preferred_size: Size,
}

impl RenderColoredBox {
    /// Creates a new colored box.
    pub fn new(color: [f32; 4], preferred_size: Size) -> Self {
        Self {
            color,
            preferred_size,
        }
    }

    /// Creates a red box.
    pub fn red(width: f64, height: f64) -> Self {
        Self::new([1.0, 0.0, 0.0, 1.0], Size::new(width, height))
    }

    /// Creates a green box.
    pub fn green(width: f64, height: f64) -> Self {
        Self::new([0.0, 1.0, 0.0, 1.0], Size::new(width, height))
    }

    /// Creates a blue box.
    pub fn blue(width: f64, height: f64) -> Self {
        Self::new([0.0, 0.0, 1.0, 1.0], Size::new(width, height))
    }

    /// Returns the color.
    pub fn color(&self) -> [f32; 4] {
        self.color
    }

    /// Sets the fill color (RGBA, each channel `0.0..=1.0`).
    ///
    pub fn set_color(&mut self, color: [f32; 4]) -> flui_rendering::RenderUpdateImpact {
        if self.color == color {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.color = color;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Returns the preferred size.
    pub fn preferred_size(&self) -> Size {
        self.preferred_size
    }

    /// Sets the preferred size.
    ///
    /// Takes effect on the next layout.
    pub fn set_preferred_size(&mut self, size: Size) -> flui_rendering::RenderUpdateImpact {
        if self.preferred_size == size {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.preferred_size = size;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl flui_foundation::inspect::Inspect for RenderColoredBox {
    fn kind(&self) -> &'static str {
        "RenderColoredBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // `color` is the defining config; the committed `size` is layered on
        // by the test harness from `RenderState`, so it is not repeated here.
        let [red, green, blue, alpha] = self.color;
        out.value(
            "color",
            flui_foundation::inspect::Value::Color(flui_foundation::inspect::Rgba::new(
                red, green, blue, alpha,
            )),
        );
    }
}

impl RenderBox for RenderColoredBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    /// The default `hit_test` misses outside the size before anything else,
    /// and the type has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constrained = ctx.constrain(self.preferred_size);
        tracing::debug!(
            "RenderColoredBox::perform_layout: preferred={:?}, constrained={:?}",
            self.preferred_size,
            constrained
        );
        Ok(constrained)
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.preferred_size.width)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.preferred_size.width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.preferred_size.height)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.preferred_size.height)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(constraints.constrain(self.preferred_size))
    }

    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, Leaf>) {
        // Local coordinates — the recorder pre-translates to this
        // node's origin. Size comes from RenderState via `ctx.size()`.
        let rect = Rect::from_origin_size(Point::ZERO, ctx.size());
        let color = Color::from_rgba_f32_array(self.color);
        ctx.draw_within(rect, |canvas| canvas.draw_rect(rect, &Paint::fill(color)));
    }
}
