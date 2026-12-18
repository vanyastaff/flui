//! A draw whose paint holds both a shader and a mask filter (ADR-0455 §2).
//!
//! The draw's coverage is blurred as a mask-filtered draw without a shader
//! is, in opaque white, into an isolated layer; the shader is then drawn
//! `SrcIn` over the layer, so each pixel holds the shader's colour times the
//! blurred coverage, and the layer composites with the paint's blend mode.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    paint::{BlendMode, Paint, PaintStyle},
    styling::Color,
};

use super::FramePainter;
use crate::record::batches::DrawBatcher;

impl FramePainter {
    /// Draws a geometry whose local bounds are `bounds` with `paint` when the
    /// paint holds both a shader and a mask filter, and returns whether it
    /// drew; `false` leaves the draw to the caller.
    ///
    /// `coverage` draws the geometry with the paint it is handed: `paint`'s
    /// style, stroke, dash and mask filter in opaque white, with no shader.
    /// `stroked` says whether the geometry is a stroke, whose width and
    /// joins reach past `bounds`.
    ///
    /// At the layer nesting limit no layer opens and the draw is left to the
    /// caller, so the `SrcIn` fill never lands on the parent's pixels.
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
        let ctm = self.current_transform_matrix();
        let Some(extent) = blurred_extent(bounds, stroked, paint, filter.sigma(), &ctm) else {
            return false;
        };
        let extent = self.clipped_extent(extent, &ctm);
        if !self.save_isolated_layer(extent, paint.blend_mode) {
            return false;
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
        // A fragment program's `uv` spans the geometry's own box, as it does
        // drawn without the blur; any other shader reads local coordinates.
        let box_drawn = {
            let super::RecordBorrows {
                mut target, state, ..
            } = self.recording();
            DrawBatcher::fill_past_box(
                &mut target,
                state,
                shaded_box(bounds, stroked, paint),
                extent,
                &fill,
            )
        };
        if !box_drawn {
            self.draw_rect(extent, &fill);
        }

        self.restore_layer();
        true
    }

    /// `extent` cut to the local preimage of the clip bounds grown by two
    /// device pixels, which holds every pixel the layer can show: a draw
    /// under a nearly singular transform grows its extent past any clip in
    /// local units, and the `SrcIn` fill over it is cut to what lands.
    fn clipped_extent(&mut self, extent: Rect<f64>, ctm: &Matrix4) -> Rect<f64> {
        let clip = self.clip_bounds().expand(2.0);
        let Some(inverse) = ctm.try_inverse() else {
            return extent;
        };
        let preimage = inverse.transform_rect(&clip);
        if !preimage.is_finite() {
            return extent;
        }
        extent
            .intersect(&preimage)
            .unwrap_or_else(|| Rect::from_xywh(extent.left(), extent.top(), 0.0, 0.0))
    }
}

/// The box a fragment program's `uv` spans when the geometry draws without a
/// blur: `bounds`, grown by half the stroke's width for a stroke, a negative
/// width a hairline.
fn shaded_box(bounds: Rect<f64>, stroked: bool, paint: &Paint) -> Rect<f64> {
    let half_width = if stroked {
        0.5 * paint.stroke_width.max(0.0)
    } else {
        0.0
    };
    Rect::from_ltrb(
        bounds.left().min(bounds.right()) - half_width,
        bounds.top().min(bounds.bottom()) - half_width,
        bounds.left().max(bounds.right()) + half_width,
        bounds.top().max(bounds.bottom()) + half_width,
    )
}

/// `bounds` grown, in local units, past every device pixel the blurred draw
/// reaches under `ctm`; `None` when the result is not finite, a singular
/// `ctm` included.
///
/// A stroke reaches `stroke_miter_limit` half-widths past its geometry at a
/// miter and √2 at a square cap; a width of zero or less is a hairline, one
/// device pixel. The blur reaches three device sigma (all but 0.3% of the
/// Gaussian) and a pixel more, its device sigma at most `sigma` times the
/// longest row or column of the linear part `M`: the path's blur takes each
/// row, a shape's analytic blur the longest column. A device unit is at most
/// `‖M‖_F / |det M|` local units: `M`'s smallest singular value is
/// `|det M|` over its largest, which `‖M‖_F` bounds.
fn blurred_extent(
    bounds: Rect<f64>,
    stroked: bool,
    paint: &Paint,
    sigma: f64,
    ctm: &Matrix4,
) -> Option<Rect<f64>> {
    // Column-major: device x = a·x + c·y, device y = b·x + d·y.
    let [a, b, c, d] = [ctm.m[0], ctm.m[1], ctm.m[4], ctm.m[5]];
    let longest = a.hypot(b).max(c.hypot(d)).max(a.hypot(c)).max(b.hypot(d));
    let local_per_device = a.hypot(b).hypot(c.hypot(d)) / (a * d - b * c).abs();
    let stroke = if stroked {
        0.5 * paint.stroke_width.max(0.0) * paint.stroke_miter_limit.max(std::f64::consts::SQRT_2)
    } else {
        0.0
    };
    let reach = stroke + (3.0 * sigma * longest + 2.0) * local_per_device;
    let extent = Rect::from_ltrb(
        bounds.left().min(bounds.right()) - reach,
        bounds.top().min(bounds.bottom()) - reach,
        bounds.left().max(bounds.right()) + reach,
        bounds.top().max(bounds.bottom()) + reach,
    );
    extent.is_finite().then_some(extent)
}
