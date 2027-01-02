//! Strokes and rings of rounded boxes that one `EllipticalRectInstance` draws
//! (ADR-0427 §1): the stroke of a box whose corners are not all circular, the
//! ring of a `draw_drrect` whose inner box nests in its outer one but is not
//! the concentric band `bands.rs` draws as a `RectInstance`, and the band of a
//! border whose sides differ.
//!
//! None is a level set of one box's distance. A stroke covers every point
//! within half its width of the contour, which `rect_elliptical.wgsl` reads
//! from the contour's Euclidean distance; a ring is the outer box's coverage
//! less the inner box's. The offset of an ellipse is not an ellipse, so a
//! ring whose inner corners are the outer ones less the width is not the band
//! `-w <= d <= 0` of the outer box.

use flui_foundation::geometry::{EdgeInsets, RRect, Rect};
use flui_painting::{BorderBand, EdgePlacement, paint::Paint, styling::Color};

use super::{
    super::{
        command_ir::{DrawRun, DrawSegment},
        instancing::{EllipticalRectInstance, FittedPlacement, RectInstance},
        state_stack::{GpuStateStack, GridRect, NotSnapped},
    },
    DrawBatcher, RecordTarget,
    bands::{band_sides_stay_apart, fitted_local_insets, grid_scale, side_scales, uniform_inset},
    corners::BoxCorners,
    rings::{fitted_ring, fitted_rrect, reaches_past_a_side, rrect_strictly_nests},
};

/// Whether `hole` is two device pixels or more on an axis under the drawing transform. A hole that
/// was fitted to the grid is a whole number of pixels there, but for the rounding of the division
/// into local units, which the slack takes.
fn spans_two_pixels(hole: &RRect, state: &GpuStateStack) -> bool {
    const TWO: f64 = 2.0 - 1.0 / 1024.0;
    let [across, down] = side_scales(state);
    hole.width() * across >= TWO || hole.height() * down >= TWO
}

/// The horizontal and vertical semi-axes of the corners of `rrect`, `[top_left, top_right,
/// bottom_right, bottom_left]`.
fn corner_axes(rrect: &RRect) -> ([f64; 4], [f64; 4]) {
    let corners = [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ];
    (
        corners.map(|radius| radius.x),
        corners.map(|radius| radius.y),
    )
}

impl DrawBatcher {
    /// Records the stroke of `width` local units centred on the contour of
    /// `rrect`, a [`super::bands::contour_stroke_width`] stroke, as one
    /// instance whose bounds are the stroke's ink. Only a box whose corners
    /// are not all circular is taken (`BoxCorners::Elliptical`): a circular
    /// one is the concentric band's. On the grid both edges of the ink go
    /// through [`GpuStateStack::fit_ring`] (ADR-0425 §4), as a band's do, and
    /// the stroke is recorded only when the four fitted insets are one width.
    /// Off the grid, a stroke thinner than a pixel in a box too small for its
    /// two sides to stay apart is not recorded ([`band_sides_stay_apart`]).
    /// `false` for those, when the corners are circular, when the box has no
    /// area, and when the width the instance would carry is zero in `f32`, so
    /// the caller keeps its route. A box with a coordinate that is not finite
    /// draws nothing, as its fill draws nothing, and records no error: `true`.
    pub(super) fn try_record_elliptical_stroke(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rrect: &RRect,
        width: f64,
        paint: &Paint,
    ) -> bool {
        let rrect = rrect.normalized();
        // A coordinate that is not finite places no contour, and its
        // path is refused.
        if !rrect.rect.is_finite() {
            return true;
        }
        // An inverted box has no contour to centre the stroke on; its
        // path is stroked instead.
        if !(rrect.rect.width() > 0.0 && rrect.rect.height() > 0.0) {
            return false;
        }
        let corners = [
            rrect.top_left,
            rrect.top_right,
            rrect.bottom_right,
            rrect.bottom_left,
        ];
        let BoxCorners::Elliptical { x, y } = BoxCorners::of_normalized(rrect.rect, corners) else {
            return false;
        };
        let half = width * 0.5;
        let box_rect = rrect.rect;
        let ink = Rect::from_ltrb(
            box_rect.left() - half,
            box_rect.top() - half,
            box_rect.right() + half,
            box_rect.bottom() + half,
        );
        let hole = Rect::from_ltrb(
            box_rect.left() + half,
            box_rect.top() + half,
            box_rect.right() - half,
            box_rect.bottom() - half,
        );
        let (placed, radius_scale, stroke_units) = match state.fit_ring(ink, hole) {
            Ok((fitted_ink, fitted_hole)) => {
                let scale = grid_scale(state);
                let Some(fitted_width) =
                    uniform_inset(fitted_local_insets(scale, &fitted_ink, &fitted_hole))
                else {
                    return false;
                };
                let placement = FittedPlacement::new(&fitted_ink, scale);
                let radius_scale = placement.radius_scale();
                (
                    RectInstance::rounded_rect_corners(&placement, paint.color, [0.0; 4]),
                    radius_scale,
                    fitted_width * radius_scale,
                )
            }
            // A stroke is the shader's band half its width out of the contour,
            // whose two sides the band's own rule keeps apart.
            Err(_) if !band_sides_stay_apart(state, ink, width) => return false,
            Err(route) => {
                let Some(placed) = super::shapes::affine_rect_instance(
                    target.segment,
                    state,
                    ink,
                    paint.color,
                    [0.0; 4],
                    route,
                ) else {
                    return true;
                };
                (placed, 1.0, width)
            }
        };
        // A width that fitting or the cast took to zero is the shader's fill
        // (`stroke_width` 0 fills the box), not a stroke.
        let stroke_units = stroke_units as f32;
        if !(stroke_units.is_finite() && stroke_units > 0.0) {
            return false;
        }
        let placed = if paint.anti_alias {
            placed
        } else {
            placed.aliased()
        };
        let instance =
            EllipticalRectInstance::placed_as(&placed, radius_scale, x, y).stroked(stroke_units);
        Self::record_elliptical_rect(target, state, instance);
        true
    }

    /// Records the ring between `outer` and `inner`, a solid `SrcOver` fill
    /// whose bounds went through the grid as `placed`, as one instance whose
    /// hole is `inner`. Its corners are read as the ring's path (`ring_path`) reads
    /// them (`fitted_ring`). `false` when
    /// either shape has no area or a coordinate that is not finite, or `inner`
    /// does not provably nest in `outer`
    /// (`rrect_strictly_nests`), whose difference is cut as a path (`ring_path`), and for
    /// a hole under two device pixels on both axes that a side cuts an arc of.
    pub(super) fn try_record_elliptical_ring(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        (outer, inner): (RRect, RRect),
        placed: Result<(GridRect, GridRect), NotSnapped>,
        paint: &Paint,
    ) -> bool {
        let (outer, inner) = fitted_ring(&outer, &inner, &placed);
        let has_area =
            |shape: &RRect| shape.rect.is_finite() && shape.width() > 0.0 && shape.height() > 0.0;
        if !(has_area(&outer) && has_area(&inner) && rrect_strictly_nests(&outer, &inner)) {
            return false;
        }
        // The shader draws a hole this short by an area that a cut arc does not have.
        if !spans_two_pixels(&inner, state) && reaches_past_a_side(&inner) {
            return false;
        }
        let (box_instance, radius_scale, insets) = match placed {
            Ok((fitted_outer, fitted_inner)) => {
                let scale = grid_scale(state);
                let placement = FittedPlacement::new(&fitted_outer, scale);
                let radius_scale = placement.radius_scale();
                (
                    RectInstance::rounded_rect_corners(&placement, paint.color, [0.0; 4]),
                    radius_scale,
                    fitted_local_insets(scale, &fitted_outer, &fitted_inner)
                        .map(|inset| inset * radius_scale),
                )
            }
            Err(route) => {
                let Some(placed) = super::shapes::affine_rect_instance(
                    target.segment,
                    state,
                    outer.rect,
                    paint.color,
                    [0.0; 4],
                    route,
                ) else {
                    return true;
                };
                (
                    placed,
                    1.0,
                    [
                        inner.rect.left() - outer.rect.left(),
                        inner.rect.top() - outer.rect.top(),
                        outer.rect.right() - inner.rect.right(),
                        outer.rect.bottom() - inner.rect.bottom(),
                    ],
                )
            }
        };
        let box_instance = if paint.anti_alias {
            box_instance
        } else {
            box_instance.aliased()
        };
        let (outer_x, outer_y) = corner_axes(&outer);
        let (inner_x, inner_y) = corner_axes(&inner);
        let instance =
            EllipticalRectInstance::placed_as(&box_instance, radius_scale, outer_x, outer_y)
                .with_hole(insets, radius_scale, inner_x, inner_y);
        Self::record_elliptical_rect(target, state, instance);
        true
    }

    /// Records the band of a border whose sides differ as one instance, its edges on the grid where
    /// the band asks for it (ADR-0425 §4). The hole is [`BorderBand::hole`], which nests in the box
    /// by construction. A box without area, or one that is not finite, draws nothing.
    pub(super) fn record_border(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        band: &BorderBand,
    ) {
        let outer = fitted_rrect(&band.outer);
        if !(outer.rect.is_finite() && outer.width() > 0.0 && outer.height() > 0.0) {
            return;
        }
        let EdgeInsets {
            top,
            right,
            bottom,
            left,
        } = band.drawn_widths();
        let widths = [left, top, right, bottom];
        let hole_within = |outer: RRect, [left, top, right, bottom]: [f64; 4]| {
            let widths = EdgeInsets::new(top, right, bottom, left);
            BorderBand::new(outer, widths, band.colors).hole()
        };
        let hole = hole_within(outer, widths);
        // A band without a hole is fitted as a fill, and its widths say where its colours meet.
        let placed = match hole {
            _ if band.edges == EdgePlacement::AsRecorded => Err(NotSnapped::Shape),
            Some(hole) => state
                .fit_ring(outer.rect, hole.rect)
                .map(|(outer, hole)| (outer, Some(hole))),
            None => state.fit_edges(outer.rect).map(|outer| (outer, None)),
        };
        let (placed_box, radius_scale, widths, outer) = match placed {
            Ok((fitted_outer, fitted_hole)) => {
                let scale = grid_scale(state);
                let placement = FittedPlacement::new(&fitted_outer, scale);
                (
                    RectInstance::rounded_rect_corners(&placement, Color::TRANSPARENT, [0.0; 4]),
                    placement.radius_scale(),
                    fitted_hole.map_or(widths, |hole| {
                        fitted_local_insets(scale, &fitted_outer, &hole)
                    }),
                    fitted_rrect(&RRect {
                        rect: fitted_outer.local(),
                        ..outer
                    }),
                )
            }
            Err(route) => {
                let Some(placed) = super::shapes::affine_rect_instance(
                    target.segment,
                    state,
                    outer.rect,
                    Color::TRANSPARENT,
                    [0.0; 4],
                    route,
                ) else {
                    return;
                };
                (placed, 1.0, widths, outer)
            }
        };
        // The shader draws a hole under two device pixels on both axes by an area that an arc cut by
        // a side does not have, so the band covers such a hole.
        let has_hole = hole
            .and_then(|_| hole_within(outer, widths))
            .is_some_and(|hole| {
                let (x, y) = corner_axes(&hole);
                spans_two_pixels(&hole, state)
                    || (x.iter().all(|&x| x <= hole.width())
                        && y.iter().all(|&y| y <= hole.height()))
            });
        let (x, y) = corner_axes(&outer);
        let instance = EllipticalRectInstance::placed_as(&placed_box, radius_scale, x, y)
            .with_sides(
                widths.map(|width| width * radius_scale),
                band.colors,
                has_hole,
            );
        Self::record_elliptical_rect(target, state, instance);
    }

    /// Appends `instance` to the segment's elliptical batch as a run of its
    /// own, under the state's clip and scissor.
    pub(super) fn record_elliptical_rect(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        instance: EllipticalRectInstance,
    ) {
        let clip_id = Self::intern_state_clip(target, state);
        let batch = &mut target.segment.elliptical_rect_batch;
        let _ = batch.add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
        let run = batch.len().saturating_sub(1)..batch.len();
        target
            .segment
            .record_run(DrawRun::EllipticalRect(run), state.clip_chain_ref());
        DrawSegment::push_scissor_region(
            &mut target.segment.budget,
            &mut target.segment.elliptical_rect_scissors,
            state.current_scissor(),
        );
    }
}
