//! A draw whose paint holds both a shader and a mask filter (ADR-0455 §2).
//!
//! The draw's coverage is blurred as a mask-filtered draw without a shader
//! is, in opaque white, into an isolated layer; the shader is then drawn
//! `SrcIn` over the layer, so each pixel holds the shader's colour times the
//! blurred coverage, and the layer composites with the paint's blend mode.

use flui_foundation::geometry::Rect;
use flui_painting::{
    paint::{BlendMode, Paint, PaintStyle},
    styling::Color,
};

use super::FramePainter;

impl FramePainter {
    /// Draws a geometry whose local bounds are `bounds` with `paint` when the
    /// paint holds both a shader and a mask filter, and returns whether it
    /// drew; `false` leaves the draw to the caller.
    ///
    /// `coverage` draws the geometry with the paint it is handed: `paint`'s
    /// style, stroke, dash and mask filter in opaque white, with no shader.
    /// `stroked` says whether the geometry is a stroke, whose width and
    /// joins reach past `bounds`.
    pub(super) fn draw_mask_blurred_shader(
        &mut self,
        bounds: Rect<f64>,
        stroked: bool,
        paint: &Paint,
        coverage: impl FnOnce(&mut Self, &Paint),
    ) -> bool {
        let Some(filter) = paint.mask_filter else {
            return false;
        };
        if !paint.has_shader() {
            return false;
        }
        let Some(extent) = blurred_extent(bounds, stroked, paint, filter.sigma()) else {
            return false;
        };

        let depth = self.compositor.depth();
        self.save_layer(
            Some(extent),
            &Paint::fill(Color::BLACK).with_blend_mode(paint.blend_mode),
        );
        if self.compositor.depth() > depth {
            // The shader's `SrcIn` reads the coverage alone: a layer spliced
            // into its parent would read what lies under it.
            self.compositor.force_current_layer_isolation();
        }

        let mut mask = paint.clone();
        mask.shader = None;
        mask.color = Color::WHITE;
        mask.blend_mode = BlendMode::SrcOver;
        coverage(self, &mask);

        let mut fill = paint.clone();
        fill.style = PaintStyle::Fill;
        fill.mask_filter = None;
        fill.dash_pattern = None;
        fill.blend_mode = BlendMode::SrcIn;
        fill.anti_alias = false;
        self.draw_rect(extent, &fill);

        self.restore_layer();
        true
    }
}

/// `bounds` grown by what a stroke adds past its geometry and by the blur's
/// reach, in local units; `None` when the result is not finite.
///
/// A miter reaches `stroke_miter_limit` half-widths past its corner and a
/// square cap √2; three sigma holds all but 0.3% of the Gaussian, and one
/// more unit holds a hairline's pixel at scale 1.
fn blurred_extent(
    bounds: Rect<f64>,
    stroked: bool,
    paint: &Paint,
    sigma: f64,
) -> Option<Rect<f64>> {
    let stroke = if stroked {
        0.5 * paint.stroke_width * paint.stroke_miter_limit.max(std::f64::consts::SQRT_2)
    } else {
        0.0
    };
    let reach = stroke + 3.0 * sigma + 1.0;
    let extent = Rect::from_ltrb(
        bounds.left().min(bounds.right()) - reach,
        bounds.top().min(bounds.bottom()) - reach,
        bounds.left().max(bounds.right()) + reach,
        bounds.top().max(bounds.bottom()) + reach,
    );
    extent.is_finite().then_some(extent)
}
