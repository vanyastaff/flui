//! Concentric bands: a ring between a rounded box and the same box deflated
//! by one width, drawn as one `RectInstance` with `stroke_width` set instead
//! of the ring's path (ADR-0427 §1).
//!
//! The band covers `-w <= d <= 0` of the outer box's exact distance `d`.
//! Inside a rounded box the level set `d = -w` is the box deflated by `w`,
//! each radius `max(r - w, 0)`, so a ring is a band exactly when its inner
//! shape is that deflation: [`concentric_band_width`] tests it.

use flui_foundation::geometry::{RRect, Radius, Rect};
use flui_painting::{
    paint::{BlendMode, Paint, PaintStyle, StrokeJoin},
    styling::Color,
};

use super::{
    super::state_stack::{GpuStateStack, GridRect},
    DrawBatcher, RecordTarget,
};

/// The relative tolerance within which two recorded lengths are one length:
/// the insets and radii a layout computes in `f64` from the same width.
const SAME_LENGTH: f64 = 1e-9;

fn same_length(a: f64, b: f64) -> bool {
    (a - b).abs() <= SAME_LENGTH * a.abs().max(b.abs()).max(1.0)
}

fn corners(rrect: &RRect) -> [Radius<f64>; 4] {
    [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ]
}

/// The width of the band `outer` minus `inner` covers, when `inner` is
/// `outer` deflated by one positive width on every side with each radius
/// `max(r - w, 0)` and every outer corner circular; `None` for any other
/// ring, which is drawn another way.
pub(super) fn concentric_band_width(outer: &RRect, inner: &RRect) -> Option<f64> {
    let outer = outer.normalized();
    let inner = inner.normalized();
    if !crate::record::instancing::is_direct_circular_box(outer.rect, corners(&outer)) {
        return None;
    }
    let width = inner.rect.left() - outer.rect.left();
    let insets = [
        inner.rect.top() - outer.rect.top(),
        outer.rect.right() - inner.rect.right(),
        outer.rect.bottom() - inner.rect.bottom(),
    ];
    let positive = width.is_finite() && width > 0.0;
    if !positive || !insets.iter().all(|&i| same_length(i, width)) {
        return None;
    }
    if !(inner.rect.width() > 0.0 && inner.rect.height() > 0.0) {
        return None;
    }
    let deflated = corners(&outer).map(|radius| (radius.x - width).max(0.0));
    corners(&inner)
        .into_iter()
        .zip(deflated)
        .all(|(radius, expected)| {
            same_length(radius.x, expected) && same_length(radius.y, expected)
        })
        .then_some(width)
}

/// Whether `paint` draws a solid colour through the instanced pipeline,
/// which blends `SrcOver` only and carries no shader.
pub(super) fn solid_source_over(paint: &Paint) -> bool {
    paint.blend_mode == BlendMode::SrcOver
        && !paint.has_shader()
        && !DrawBatcher::shades_with_gradient_pipeline(paint)
}

/// Whether `paint` strokes a square corner of a box to a point: a miter join
/// whose finite limit admits the miter of a right angle, `√2` half-widths long. A
/// lower limit bevels it, as a bevel join does.
pub(super) fn miters_square_corners(paint: &Paint) -> bool {
    paint.stroke_join == StrokeJoin::Miter
        && paint.stroke_miter_limit.is_finite()
        && paint.stroke_miter_limit >= std::f64::consts::SQRT_2
}

/// The width of a stroke that a distance field may draw: a solid
/// `SrcOver` stroke, not dashed, of a positive width. `None` for any other
/// stroke.
fn solid_stroke_width(paint: &Paint) -> Option<f64> {
    let width = paint.stroke_width;
    (paint.style == PaintStyle::Stroke
        && solid_source_over(paint)
        && paint.dash_pattern.is_none()
        && width.is_finite()
        && width > 0.0)
        .then_some(width)
}

fn is_rounded(radius: Radius<f64>) -> bool {
    radius.x > 0.0 && radius.y > 0.0
}

/// The width of a stroke of `rrect` whose ink is every point within half the
/// width of its contour, which a distance field draws exactly: a solid
/// `SrcOver` stroke, not dashed, of a positive width, on corners that are all
/// rounded on both axes or meet in a round join. A square corner under a
/// miter or bevel join has ink the distance does not reach. `None` for any
/// other stroke.
pub(super) fn contour_stroke_width(rrect: &RRect, paint: &Paint) -> Option<f64> {
    let rounded = corners(&rrect.normalized()).into_iter().all(is_rounded);
    solid_stroke_width(paint).filter(|_| rounded || paint.stroke_join == StrokeJoin::Round)
}

/// The outer box of a stroke of `rrect` whose ink is a concentric band of
/// the stroke's width: a solid `SrcOver` stroke, not dashed, on circular
/// corners at most half the shorter side long, so its outer edge is the box
/// moved out by half the width with each radius `r + w/2`. A square corner
/// stays square where the join miters it ([`miters_square_corners`]) and takes
/// the radius `w/2` under a round join. `None` for any other stroke, a
/// bevelled square corner among them.
pub(super) fn stroke_band_outer(rrect: &RRect, paint: &Paint) -> Option<RRect> {
    let rrect = rrect.normalized();
    let half = solid_stroke_width(paint)? * 0.5;
    if !crate::record::instancing::is_direct_circular_box(rrect.rect, corners(&rrect)) {
        return None;
    }
    if paint.stroke_join == StrokeJoin::Round || corners(&rrect).into_iter().all(is_rounded) {
        Some(rrect.inflate(half))
    } else {
        miters_square_corners(paint).then(|| offset_with_square_corners(&rrect, half))
    }
}

/// The two boxes whose difference is the ink of a mitred stroke of `rrect`
/// with circular corners, one of them longer than half the shorter side (the
/// top corners of a tall tab), which no band draws
/// ([`stroke_band_outer`]). `None` for any other stroke.
pub(super) fn mitred_stroke_ring(rrect: &RRect, paint: &Paint) -> Option<(RRect, RRect)> {
    let rrect = rrect.normalized();
    let half = solid_stroke_width(paint)? * 0.5;
    let circular = corners(&rrect)
        .into_iter()
        .all(|radius| radius.x == radius.y || !is_rounded(radius));
    (circular && miters_square_corners(paint)).then(|| {
        (
            offset_with_square_corners(&rrect, half),
            offset_with_square_corners(&rrect, -half),
        )
    })
}

/// `rrect` with its sides and the arcs of its rounded corners moved out by
/// `by`, its square corners left square.
fn offset_with_square_corners(rrect: &RRect, by: f64) -> RRect {
    let moved = rrect.inflate(by);
    let corner = |from: Radius<f64>, moved: Radius<f64>| {
        if is_rounded(from) {
            moved
        } else {
            Radius::ZERO
        }
    };
    RRect::from_rect_and_corners(
        moved.rect,
        corner(rrect.top_left, moved.top_left),
        corner(rrect.top_right, moved.top_right),
        corner(rrect.bottom_right, moved.bottom_right),
        corner(rrect.bottom_left, moved.bottom_left),
    )
}

/// The device scale on each axis of the grid a [`GpuStateStack::fit_ring`]
/// result was fitted on.
pub(super) fn grid_scale(state: &GpuStateStack) -> [f64; 2] {
    state
        .ctm()
        .pixel_frame()
        .expect("BUG: a fitted ring is fitted on a Direct grid")
        .scale()
}

/// The sides of the fitted ring `outer` less `inner`, `[left, top, right,
/// bottom]` in local units, on a grid of device `scale`.
pub(super) fn fitted_local_insets(scale: [f64; 2], outer: &GridRect, inner: &GridRect) -> [f64; 4] {
    let (outer, inner) = (outer.device(), inner.device());
    [
        (inner.left() - outer.left()) / scale[0],
        (inner.top() - outer.top()) / scale[1],
        (outer.right() - inner.right()) / scale[0],
        (outer.bottom() - inner.bottom()) / scale[1],
    ]
}

/// The one width the four `insets` share, `None` when fitting left them
/// different.
pub(super) fn uniform_inset(insets: [f64; 4]) -> Option<f64> {
    let width = insets[0];
    insets
        .iter()
        .all(|&inset| (inset - width).abs() <= 1e-6 * width.max(1.0))
        .then_some(width)
}

/// How many device pixels apart the drawing transform puts the sides of a box, for each local unit
/// between them: the left and right ones, and the top and bottom ones.
///
/// The edges `x = left` and `x = right` lie `|det| / |M e_y|` device pixels apart per local unit,
/// whatever the rotation or skew, and likewise `y` with `M e_x`.
pub(super) fn side_scales(state: &GpuStateStack) -> [f64; 2] {
    let m = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
    let det = (m.x_axis.x * m.y_axis.y - m.x_axis.y * m.y_axis.x).abs();
    [
        det / m.y_axis.x.hypot(m.y_axis.y),
        det / m.x_axis.x.hypot(m.x_axis.y),
    ]
}

/// Whether the band of `width` local units inside `rect` keeps its two
/// opposite sides apart on each axis as the band shader draws it under the
/// drawing transform.
///
/// A side thinner than one device pixel is drawn one pixel wide about
/// its centre line, `width / 2` inside the box (`bandCoverage`,
/// `include/sdf.wgsl`), and its smoothstep edges reach one device pixel
/// either side of that line. The shader's field measures only the nearer
/// side, so where the reaches of two opposite sides overlap a fragment loses
/// one of them: their centre lines lie `(extent - width)` device pixels apart,
/// and they stay apart when that is at least two. A side a pixel or more wide
/// is drawn at its width, as any analytic box is.
pub(super) fn band_sides_stay_apart(state: &GpuStateStack, rect: Rect<f64>, width: f64) -> bool {
    [rect.width(), rect.height()]
        .into_iter()
        .zip(side_scales(state))
        .all(|(extent, per_unit)| width * per_unit >= 1.0 || (extent - width) * per_unit >= 2.0)
}

impl DrawBatcher {
    /// Records the band of `width` local units inside `outer`, whose
    /// corners are circular. On the grid both edges go through
    /// [`GpuStateStack::fit_ring`] (ADR-0425 §4) and the band is recorded
    /// only when the four fitted insets are one width; `false` when it is
    /// not, so the caller draws the ring's path. Off the grid, a band
    /// thinner than a pixel in a box too small for its two sides to stay
    /// apart is the ring's path too ([`band_sides_stay_apart`]).
    pub(super) fn try_record_concentric_band(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        outer: &RRect,
        width: f64,
        paint: &Paint,
    ) -> bool {
        let outer = outer.normalized();
        let inner_rect = Rect::from_ltrb(
            outer.rect.left() + width,
            outer.rect.top() + width,
            outer.rect.right() - width,
            outer.rect.bottom() - width,
        );
        let radii = corners(&outer).map(|radius| radius.x as f32);
        let color: Color = paint.color;
        let instance = match state.fit_ring(outer.rect, inner_rect) {
            Ok((fitted_outer, fitted_inner)) => {
                let scale = grid_scale(state);
                let Some(fitted_width) =
                    uniform_inset(fitted_local_insets(scale, &fitted_outer, &fitted_inner))
                else {
                    return false;
                };
                let placement =
                    crate::record::instancing::FittedPlacement::new(&fitted_outer, scale);
                let band_units = fitted_width * placement.radius_scale();
                crate::record::instancing::RectInstance::rounded_rect_corners(
                    &placement, color, radii,
                )
                .band(band_units as f32)
            }
            Err(_) if !band_sides_stay_apart(state, outer.rect, width) => return false,
            Err(route) => {
                let Some(instance) = super::shapes::affine_rect_instance(
                    target.segment,
                    state,
                    outer.rect,
                    color,
                    radii,
                    route,
                ) else {
                    return true;
                };
                instance.band(width as f32)
            }
        };
        if !instance.stroke_width.is_finite() {
            return false;
        }
        let instance = if paint.anti_alias {
            instance
        } else {
            instance.aliased()
        };
        Self::push_rect_instance(target, state, instance);
        true
    }
}
