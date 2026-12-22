//! Path tessellation using Lyon
//!
//! Converts vector paths (curves, lines, arcs) into triangle meshes
//! suitable for GPU rendering.

use flui_foundation::geometry::{Point, RRect, Rect};
use flui_painting::styling::Color;
use flui_painting::{paint::Paint, paint::StrokeCap, paint::StrokeJoin};
use lyon::{
    path::{FillRule, Path},
    tessellation::{
        BuffersBuilder, FillOptions, FillTessellator, FillVertex, StrokeOptions, StrokeTessellator,
        StrokeVertex, VertexBuffers,
    },
};
use thiserror::Error;

use crate::record::state_stack::{Fitted, NotSnapped};
use crate::record::vertex::Vertex;

mod dash;

/// Device-space chord-error budget for curve flattening, in device pixels.
///
/// Mirrors Impeller's `kCircleTolerance = 0.1f` (`impeller/tessellator/
/// tessellator.h`): a curve is subdivided until its chord deviates from the
/// true arc by at most this many *device* pixels. FLUI bakes the world
/// transform into vertices after tessellation (`shape.wgsl` has no model
/// matrix), so the local-space tolerance handed to lyon must be pre-divided by
/// the transform's scale to keep the device-space error constant; see
/// [`Tessellator::set_max_scale`]. A dashed stroke's walk measures its curves
/// at the same tolerance, and lyon flattens each dash's curve pieces at it.
const DEVICE_FILL_TOLERANCE: f32 = 0.1;

/// Minimum local-space flattening tolerance accepted by `lyon::geom` (`cubic_bezier`
/// asserts `tolerance >= Scalar::EPSILON * Scalar::EPSILON`; `8x` leaves headroom
/// for internal subdivision factors inside `FillTessellator` and `StrokeTessellator`).
const MIN_FLATTEN_TOLERANCE: f32 =
    8.0 * <f32 as lyon::geom::Scalar>::EPSILON * <f32 as lyon::geom::Scalar>::EPSILON;

/// The relative slack on a miter limit, above the `f32` rounding of a
/// join's ratio in Lyon, so a ratio equal to the limit keeps its miter.
const MITER_LIMIT_SLACK: f64 = 1e-5;

/// Maximum effective scale for pre-dividing [`DEVICE_FILL_TOLERANCE`], shared by
/// [`Tessellator::set_max_scale`] and `path_cache` so cache keys and tolerances agree.
pub(crate) const MAX_TESSELLATION_SCALE: f32 = DEVICE_FILL_TOLERANCE / MIN_FLATTEN_TOLERANCE;

#[inline]
pub(crate) fn clamp_tessellation_scale(max_scale: f32) -> f32 {
    if max_scale.is_finite() && max_scale > f32::EPSILON {
        max_scale.min(MAX_TESSELLATION_SCALE)
    } else {
        1.0
    }
}

/// The width lyon strokes `stroke_width` at under a world scale of
/// `max_scale` (already clamped by [`clamp_tessellation_scale`]): a width of 0
/// or less is a hairline one device pixel wide (ADR-0098 §6), and so depends on
/// the scale.
#[inline]
pub(crate) fn stroke_line_width(stroke_width: f64, max_scale: f32) -> f32 {
    if stroke_width <= 0.0 {
        1.0 / max_scale.max(f32::EPSILON)
    } else {
        stroke_width as f32
    }
}

/// Cleans finite non-positive corners to `Radius::ZERO` before calling
/// [`RRect::normalized`], preserving any non-finite input so downstream finiteness
/// checks reject invalid geometry instead of converting `NaN` into sharp corners.
pub(crate) fn clean_and_normalize_rrect(rrect: &RRect) -> RRect {
    let corners = [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ];
    if !rrect.rect.is_finite()
        || !corners
            .into_iter()
            .all(|r| r.x.is_finite() && r.y.is_finite())
    {
        return *rrect;
    }
    let clean = |r: flui_foundation::geometry::Radius<f64>| {
        if r.x > 0.0 && r.y > 0.0 {
            r
        } else {
            flui_foundation::geometry::Radius::ZERO
        }
    };
    RRect::from_rect_and_corners(
        rrect.rect,
        clean(corners[0]),
        clean(corners[1]),
        clean(corners[2]),
        clean(corners[3]),
    )
    .normalized()
}

/// Whether every corner of `rrect` is square.
fn is_plain_rect(rrect: &RRect) -> bool {
    [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ]
    .iter()
    .all(|radius| radius.x == 0.0 || radius.y == 0.0)
}

/// The closed contour of `rect`, clockwise from the top left.
fn rect_contour(rect: Rect<f64>) -> [lyon::path::PathEvent; 5] {
    use lyon::path::PathEvent;
    let p0 = lyon::geom::point(rect.left() as f32, rect.top() as f32);
    let p1 = lyon::geom::point(rect.right() as f32, rect.top() as f32);
    let p2 = lyon::geom::point(rect.right() as f32, rect.bottom() as f32);
    let p3 = lyon::geom::point(rect.left() as f32, rect.bottom() as f32);
    [
        PathEvent::Begin { at: p0 },
        PathEvent::Line { from: p0, to: p1 },
        PathEvent::Line { from: p1, to: p2 },
        PathEvent::Line { from: p2, to: p3 },
        PathEvent::End {
            last: p3,
            first: p0,
            close: true,
        },
    ]
}

/// Conservative `O(1)` check that `inner` lies strictly inside `outer` (`inner ⊆ outer`),
/// allowing [`Tessellator::tessellate_drrect`] to skip boolean polygon clipping in the
/// common concentric-border case, and an elliptical ring to draw as one instance that takes
/// the inner shape's coverage from the outer one's.
pub(crate) fn rrect_strictly_nests(outer: &RRect, inner: &RRect) -> bool {
    if !(inner.left() >= outer.left()
        && inner.top() >= outer.top()
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom())
    {
        return false;
    }
    let half_ow = outer.width() * 0.5;
    let half_oh = outer.height() * 0.5;
    let check_corner = |out_r: flui_foundation::geometry::Radius<f64>,
                        in_r: flui_foundation::geometry::Radius<f64>,
                        out_edge_x: f64,
                        out_edge_y: f64,
                        in_edge_x: f64,
                        in_edge_y: f64,
                        sx: f64,
                        sy: f64|
     -> bool {
        if !(out_r.x > 0.0 && out_r.y > 0.0) {
            return true;
        }
        if out_r.x > half_ow || out_r.y > half_oh {
            return false;
        }
        // The inner shape stops short of the outer corner's radius box on
        // one axis, so no point of it reaches the outer arc.
        if sx * (in_edge_x - out_edge_x) >= out_r.x || sy * (in_edge_y - out_edge_y) >= out_r.y {
            return true;
        }
        let ocx = out_edge_x + sx * out_r.x;
        let ocy = out_edge_y + sy * out_r.y;
        let (icx, icy, r_max) = if in_r.x > 0.0 && in_r.y > 0.0 {
            (
                in_edge_x + sx * in_r.x,
                in_edge_y + sy * in_r.y,
                (in_r.x / out_r.x).max(in_r.y / out_r.y),
            )
        } else {
            (in_edge_x, in_edge_y, 0.0)
        };
        let dx = (sx * (ocx - icx)).max(0.0) / out_r.x;
        let dy = (sy * (ocy - icy)).max(0.0) / out_r.y;
        dx.hypot(dy) + r_max <= 1.0
    };
    check_corner(
        outer.top_left,
        inner.top_left,
        outer.left(),
        outer.top(),
        inner.left(),
        inner.top(),
        1.0,
        1.0,
    ) && check_corner(
        outer.top_right,
        inner.top_right,
        outer.right(),
        outer.top(),
        inner.right(),
        inner.top(),
        -1.0,
        1.0,
    ) && check_corner(
        outer.bottom_right,
        inner.bottom_right,
        outer.right(),
        outer.bottom(),
        inner.right(),
        inner.bottom(),
        -1.0,
        -1.0,
    ) && check_corner(
        outer.bottom_left,
        inner.bottom_left,
        outer.left(),
        outer.bottom(),
        inner.left(),
        inner.bottom(),
        1.0,
        -1.0,
    )
}

/// Map a FLUI [`PathFillType`](flui_painting::paint::PathFillType) to lyon's
/// [`FillRule`]. FLUI defaults to non-zero winding; lyon's
/// `FillOptions::default()` defaults to even-odd, so this mapping must be
/// applied explicitly for every filled FLUI path.
fn fill_rule_for(fill_type: flui_painting::paint::PathFillType) -> FillRule {
    match fill_type {
        flui_painting::paint::PathFillType::NonZero => FillRule::NonZero,
        flui_painting::paint::PathFillType::EvenOdd => FillRule::EvenOdd,
    }
}

/// Errors that can occur during tessellation
///
/// `#[non_exhaustive]` future-compat marker.
#[derive(Debug, Error)]
#[non_exhaustive]
pub(crate) enum TessellationError {
    #[error("Fill tessellation failed: {0}")]
    FillFailed(String),

    #[error("Stroke tessellation failed: {0}")]
    StrokeFailed(String),
    // No `InvalidPath` variant: a workspace-wide search found no code that
    // would need to construct one. The tessellator's surface builders
    // (`Path::builder().begin(...).line_to(...).build()`) cannot produce an
    // invalid lyon `Path` through their live entry points, and the
    // similarly-named `TessellationError::InvalidPath` in `flui-painting` is
    // a separate type (different message body) used only by the
    // painting-side path builder.
}

pub(crate) type Result<T> = std::result::Result<T, TessellationError>;

/// Vertex constructor for fill tessellation
struct FillVertexConstructor {
    color: Color,
}

impl lyon::tessellation::FillVertexConstructor<Vertex> for FillVertexConstructor {
    fn new_vertex(&mut self, vertex: FillVertex<'_>) -> Vertex {
        Vertex::new(
            [vertex.position().x, vertex.position().y],
            self.color.to_rgba_f32_array(),
            [0.0, 0.0],
        )
    }
}

/// Vertex constructor for stroke tessellation
struct StrokeVertexConstructor {
    color: Color,
}

impl lyon::tessellation::StrokeVertexConstructor<Vertex> for StrokeVertexConstructor {
    fn new_vertex(&mut self, vertex: StrokeVertex<'_, '_>) -> Vertex {
        Vertex::new(
            [vertex.position().x, vertex.position().y],
            self.color.to_rgba_f32_array(),
            [0.0, 0.0],
        )
    }
}

/// Path tessellator
///
/// Converts vector paths into triangle meshes using Lyon.
/// Provides both fill and stroke tessellation.
#[expect(
    clippy::struct_field_names,
    reason = "`fill_tessellator` and `stroke_tessellator` name the two lyon tessellators the struct wraps"
)]
pub(crate) struct Tessellator {
    /// Lyon fill tessellator
    fill_tessellator: FillTessellator,

    /// Lyon stroke tessellator
    stroke_tessellator: StrokeTessellator,

    /// Reusable geometry buffers
    geometry: VertexBuffers<Vertex, u32>,

    /// Reusable flattened-contour scratch buffer for the convex fill fast path.
    convex_scratch: Vec<[f32; 2]>,

    /// Reusable storage for the dashes of a dashed stroke.
    dash: dash::DashCut,

    /// Dashed strokes drawn solid since the last report
    /// ([`Self::take_dashed_strokes_drawn_solid`]).
    dashed_strokes_drawn_solid: u64,

    /// Maximum basis length of the world transform's 2D linear part.
    ///
    /// The painter bakes the world transform into vertices *after*
    /// tessellation, so flattening tolerances are pre-divided by this scale to
    /// keep the device-space chord error constant regardless of the on-screen
    /// magnification (HiDPI root scale, user `Transform.scale`). Set via
    /// [`Self::set_max_scale`] immediately before each tessellation call;
    /// defaults to `1.0` (identity transform).
    max_scale: f32,

    /// The calls into a lyon tessellator since the tessellator was made: one
    /// per filled, stroked or dashed path.
    #[cfg(test)]
    lyon_calls: u64,
}

impl Default for Tessellator {
    fn default() -> Self {
        Self {
            fill_tessellator: FillTessellator::default(),
            stroke_tessellator: StrokeTessellator::default(),
            geometry: VertexBuffers::default(),
            convex_scratch: Vec::new(),
            dash: dash::DashCut::default(),
            dashed_strokes_drawn_solid: 0,
            max_scale: 1.0,
            #[cfg(test)]
            lyon_calls: 0,
        }
    }
}

impl Tessellator {
    /// The calls into a lyon tessellator since the tessellator was made.
    #[cfg(test)]
    pub(crate) const fn lyon_calls(&self) -> u64 {
        self.lyon_calls
    }

    /// Create a new tessellator
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The dashed strokes drawn solid since the last call: a pattern that is
    /// not valid, or one that cut too many dashes or walked too many
    /// intervals (`dash::SolidDash`).
    pub(crate) fn take_dashed_strokes_drawn_solid(&mut self) -> u64 {
        std::mem::take(&mut self.dashed_strokes_drawn_solid)
    }

    /// Set the world-transform scale used to derive scale-aware flattening
    /// tolerances. `max_scale` is the maximum basis length of the transform's
    /// upper-left 2x2 (mirroring Impeller's `GetMaxBasisLengthXY`). The painter
    /// must call this immediately before tessellating so curves are subdivided
    /// finely enough at the magnification they will be drawn at.
    pub(crate) fn set_max_scale(&mut self, max_scale: f32) {
        // Guard against zero/NaN/negative collapsing tolerance to infinity and
        // extreme zoom pushing local tolerance below `lyon::geom`'s `EPSILON^2` floor.
        self.max_scale = clamp_tessellation_scale(max_scale);
    }

    /// Local-space tolerance for fill/stroke flattening at the current scale.
    ///
    /// Equals the device-space budget divided by the world scale, so that after
    /// the painter bakes the transform the on-screen chord error stays at
    /// [`DEVICE_FILL_TOLERANCE`] device pixels.
    fn fill_tolerance(&self) -> f32 {
        (DEVICE_FILL_TOLERANCE / self.max_scale).max(MIN_FLATTEN_TOLERANCE)
    }

    /// The mesh lyon just built, or none when a vertex is not finite.
    ///
    /// Lyon works in `f32`: a coordinate or a stroke width that is finite in `f64` but past
    /// `f32::MAX`, or a miter or cap that overflows past it, comes back as an infinite or `NaN`
    /// vertex, which the GPU would rasterize as garbage. Such geometry draws nothing, as a
    /// non-finite stroke width does.
    fn finite_geometry(&mut self) -> (&[Vertex], &[u32]) {
        if !self
            .geometry
            .vertices
            .iter()
            .all(Vertex::has_finite_position)
        {
            self.geometry.vertices.clear();
            self.geometry.indices.clear();
        }
        (&self.geometry.vertices, &self.geometry.indices)
    }

    /// Tessellate a filled path with the given fill rule.
    ///
    /// # Arguments
    /// * `path` - Lyon path to tessellate
    /// * `paint` - Paint style (color)
    /// * `fill_rule` - Winding rule. FLUI defaults to
    ///   [`FillRule::NonZero`]; only paths carrying an explicit
    ///   [`PathFillType::EvenOdd`](flui_painting::paint::PathFillType) use
    ///   even-odd. Convex shapes (circle/ellipse/arc/rrect/drrect) are unaffected
    ///   by the rule, so their callers pass the FLUI default.
    ///
    /// # Returns
    /// Tuple of (vertices, indices) ready for GPU upload
    pub(crate) fn tessellate_fill(
        &mut self,
        path: &Path,
        paint: &Paint,
        fill_rule: FillRule,
    ) -> Result<(&[Vertex], &[u32])> {
        self.tessellate_fill_events(path.iter(), paint, fill_rule)
    }

    /// Fast path for a single-subpath convex polygon (straight edges only,
    /// implicitly closed as in lyon fill semantics, no Bezier curves).
    ///
    /// Curves are skipped immediately so concave curve paths never pay double
    /// flattening. For pure polygons, verifies convexity and unit winding in
    /// `O(N)` (uniform cross-product sign, no 180-degree foldback, and exactly
    /// 2 direction reversals on X and Y), and emits a triangle fan directly
    /// into `self.geometry` without invoking lyon's sweep-line tessellator.
    fn try_tessellate_convex_fill(
        &mut self,
        events: impl IntoIterator<Item = lyon::path::PathEvent>,
        paint: &Paint,
    ) -> bool {
        const MAX_CONVEX_VERTICES: usize = 256;

        self.convex_scratch.clear();
        let mut subpath_count = 0_u32;

        for event in events {
            match event {
                lyon::path::PathEvent::Begin { at } => {
                    subpath_count += 1;
                    if subpath_count > 1 || !at.x.is_finite() || !at.y.is_finite() {
                        return false;
                    }
                    self.convex_scratch.push([at.x, at.y]);
                }
                lyon::path::PathEvent::Line { to, .. } => {
                    if !to.x.is_finite() || !to.y.is_finite() {
                        return false;
                    }
                    if self.convex_scratch.last().copied() != Some([to.x, to.y]) {
                        if self.convex_scratch.len() >= MAX_CONVEX_VERTICES {
                            return false;
                        }
                        self.convex_scratch.push([to.x, to.y]);
                    }
                }
                lyon::path::PathEvent::Quadratic { .. } | lyon::path::PathEvent::Cubic { .. } => {
                    return false;
                }
                lyon::path::PathEvent::End { .. } => {}
            }
        }

        if subpath_count != 1 {
            return false;
        }
        while self.convex_scratch.len() > 1
            && self.convex_scratch.last() == self.convex_scratch.first()
        {
            self.convex_scratch.pop();
        }
        let n = self.convex_scratch.len();
        if n < 3 {
            return false;
        }

        // Verify simple convexity: uniform cross-product sign (no concavity),
        // no 180-degree collinear reversal, and exactly 2 sign flips on both X
        // and Y (ruling out star polygons with winding >= 2).
        let pts = &self.convex_scratch;
        let mut cross_sign: f64 = 0.0;
        let mut first_dx: i8 = 0;
        let mut last_dx: i8 = 0;
        let mut dx_flips: u32 = 0;
        let mut first_dy: i8 = 0;
        let mut last_dy: i8 = 0;
        let mut dy_flips: u32 = 0;

        for i in 0..n {
            let p0 = pts[i];
            let p1 = pts[(i + 1) % n];
            let p2 = pts[(i + 2) % n];
            let e1x = f64::from(p1[0]) - f64::from(p0[0]);
            let e1y = f64::from(p1[1]) - f64::from(p0[1]);
            let e2x = f64::from(p2[0]) - f64::from(p1[0]);
            let e2y = f64::from(p2[1]) - f64::from(p1[1]);
            let cross = e1x * e2y - e1y * e2x;
            if !cross.is_finite() {
                return false;
            }
            if cross != 0.0 {
                if cross_sign == 0.0 {
                    cross_sign = cross;
                } else if cross * cross_sign < 0.0 {
                    return false;
                }
            } else if e1x * e2x + e1y * e2y < 0.0 {
                return false;
            }

            let sdx = if e1x > 0.0 {
                1_i8
            } else if e1x < 0.0 {
                -1_i8
            } else {
                0_i8
            };
            if sdx != 0 {
                if first_dx == 0 {
                    first_dx = sdx;
                } else if sdx != last_dx {
                    dx_flips += 1;
                }
                last_dx = sdx;
            }
            let sdy = if e1y > 0.0 {
                1_i8
            } else if e1y < 0.0 {
                -1_i8
            } else {
                0_i8
            };
            if sdy != 0 {
                if first_dy == 0 {
                    first_dy = sdy;
                } else if sdy != last_dy {
                    dy_flips += 1;
                }
                last_dy = sdy;
            }
        }
        if first_dx != 0 && last_dx != first_dx {
            dx_flips += 1;
        }
        if first_dy != 0 && last_dy != first_dy {
            dy_flips += 1;
        }
        if cross_sign == 0.0 || dx_flips != 2 || dy_flips != 2 {
            return false;
        }

        // Emit triangle fan directly into `self.geometry`.
        self.geometry.vertices.clear();
        self.geometry.indices.clear();
        let color = paint.color.to_rgba_f32_array();
        self.geometry.vertices.extend(
            self.convex_scratch
                .iter()
                .map(|&p| Vertex::new(p, color, [0.0, 0.0])),
        );
        let n_u32 = n as u32;
        self.geometry.indices.reserve((n - 2) * 3);
        for i in 1..(n_u32 - 1) {
            self.geometry.indices.push(0);
            self.geometry.indices.push(i);
            self.geometry.indices.push(i + 1);
        }
        true
    }

    fn tessellate_fill_events(
        &mut self,
        events: impl IntoIterator<Item = lyon::path::PathEvent>,
        paint: &Paint,
        fill_rule: FillRule,
    ) -> Result<(&[Vertex], &[u32])> {
        self.geometry.vertices.clear();
        self.geometry.indices.clear();

        let options = FillOptions::default()
            .with_fill_rule(fill_rule)
            .with_tolerance(self.fill_tolerance());

        #[cfg(test)]
        {
            self.lyon_calls += 1;
        }
        self.fill_tessellator
            .tessellate(
                events,
                &options,
                &mut BuffersBuilder::new(
                    &mut self.geometry,
                    FillVertexConstructor { color: paint.color },
                ),
            )
            .map_err(|e| TessellationError::FillFailed(e.to_string()))?;

        Ok(self.finite_geometry())
    }

    /// Tessellate a stroked path
    pub(crate) fn tessellate_stroke(
        &mut self,
        path: &Path,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        if let Some(ref dash) = paint.dash_pattern {
            return self.tessellate_dashed_stroke_events(|| path.iter(), paint, dash);
        }
        self.tessellate_stroke_events(path.iter(), paint)
    }

    /// Lyon's stroke options for `paint`, whose width is finite; a width of 0
    /// or less is a hairline one device pixel wide (ADR-0098 §6).
    ///
    /// The miter limit is the SVG and Skia one (ADR-0455 §3): a join is
    /// bevelled when its miter's length, from the inner corner to the outer
    /// tip, exceeds `limit` stroke widths. That ratio is `1 / sin(θ / 2)` for
    /// the angle `θ` between the segments, so a right angle keeps its miter
    /// only from a limit of √2 and a limit of 1 or less bevels every join.
    /// Lyon measures the miter from the stroke's centre, half that length, so
    /// it gets half the limit, set on the field because its builder refuses a
    /// value below 1.
    fn stroke_options(&self, paint: &Paint) -> Result<StrokeOptions> {
        use lyon::tessellation::{LineCap, LineJoin};

        let miter_limit = paint.stroke_miter_limit;
        if !miter_limit.is_finite() {
            return Err(TessellationError::StrokeFailed(
                "stroke_miter_limit must be finite".to_owned(),
            ));
        }
        let width = stroke_line_width(paint.stroke_width, self.max_scale);
        let mut options = StrokeOptions::default()
            .with_tolerance(self.fill_tolerance())
            .with_line_width(width)
            .with_line_cap(match paint.stroke_cap {
                StrokeCap::Butt => LineCap::Butt,
                StrokeCap::Round => LineCap::Round,
                StrokeCap::Square => LineCap::Square,
            })
            .with_line_join(match paint.stroke_join {
                StrokeJoin::Miter => LineJoin::Miter,
                StrokeJoin::Round => LineJoin::Round,
                StrokeJoin::Bevel => LineJoin::Bevel,
            });
        // Lyon compares in `f32`, where a right angle's ratio of √2 and a limit
        // of √2 round apart; the slack keeps a join whose ratio equals the limit
        // mitred, as SVG does, and as the analytic rectangle route does.
        options.miter_limit = (miter_limit.max(0.0) * 0.5 * (1.0 + MITER_LIMIT_SLACK)) as f32;
        Ok(options)
    }

    fn tessellate_stroke_events(
        &mut self,
        events: impl IntoIterator<Item = lyon::path::PathEvent>,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        self.geometry.vertices.clear();
        self.geometry.indices.clear();

        // Extract stroke info from Paint; width 0.0 is a 1-device-pixel hairline (ADR-0098 §6).
        if !paint.stroke_width.is_finite() {
            return Ok((&[], &[]));
        }
        let options = self.stroke_options(paint)?;

        #[cfg(test)]
        {
            self.lyon_calls += 1;
        }
        self.stroke_tessellator
            .tessellate(
                events,
                &options,
                &mut BuffersBuilder::new(
                    &mut self.geometry,
                    StrokeVertexConstructor { color: paint.color },
                ),
            )
            .map_err(|e| TessellationError::StrokeFailed(e.to_string()))?;

        Ok(self.finite_geometry())
    }

    // `tessellate_rect` and `tessellate_rounded_rect` were removed. Both
    // were forward-looking convenience wrappers that built a tiny
    // `lyon::Path` and forwarded it to `tessellate_fill`, but nothing in the
    // workspace called them: the painter draws rects through the
    // instancing path, not lyon tessellation. The two unit tests that
    // exercised them were deleted alongside the methods.

    /// Tessellates `path` as a fill or as an outline according to
    /// `paint.style`.
    ///
    /// Every shape helper that accepts a whole [`Paint`] routes through
    /// here. Filling unconditionally is not a lesser approximation of a
    /// stroke, it is a different shape: a stroked circle asked for a ring
    /// and a fill hands back a disc in the stroke colour, which covers
    /// whatever it was supposed to outline. The batch layer decides
    /// *whether* a shape is tessellated at all (instanced SDF paths take
    /// filled `SrcOver` shapes); once it has decided to tessellate, the
    /// style must survive the trip.
    fn dispatch_on_style(&mut self, path: &Path, paint: &Paint) -> Result<(&[Vertex], &[u32])> {
        if paint.style == flui_painting::paint::PaintStyle::Fill {
            self.tessellate_fill(path, paint, FillRule::NonZero)
        } else {
            self.tessellate_stroke(path, paint)
        }
    }

    /// Tessellate a circle
    pub(crate) fn tessellate_circle(
        &mut self,
        center: Point<f64>,
        radius: f32,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        if !center.x.is_finite() || !center.y.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return Ok((&[], &[]));
        }
        let mut path_builder = Path::builder();

        path_builder.add_circle(
            lyon::geom::point(center.x as f32, center.y as f32),
            radius,
            lyon::path::Winding::Positive,
        );

        let path = path_builder.build();
        // Convex shape: fill rule is moot; pass the FLUI default.
        self.dispatch_on_style(&path, paint)
    }

    /// Tessellate an ellipse
    pub(crate) fn tessellate_ellipse(
        &mut self,
        center: Point<f64>,
        radii: Point<f64>,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        if ![center.x, center.y, radii.x, radii.y]
            .into_iter()
            .all(f64::is_finite)
            || radii.x <= 0.0
            || radii.y <= 0.0
        {
            return Ok((&[], &[]));
        }
        let mut path_builder = Path::builder();

        path_builder.add_ellipse(
            lyon::geom::point(center.x as f32, center.y as f32),
            lyon::geom::vector(radii.x as f32, radii.y as f32),
            lyon::geom::Angle::radians(0.0),
            lyon::path::Winding::Positive,
        );

        let path = path_builder.build();
        // Convex shape: fill rule is moot; pass the FLUI default.
        self.dispatch_on_style(&path, paint)
    }

    /// Tessellate an arc (pie slice or arc stroke)
    ///
    /// Uses lyon's `Arc` geometry primitive to generate accurate cubic Bezier
    /// curves instead of a manual line-segment approximation.
    ///
    /// # Arguments
    /// * `rect` - Bounding rectangle of the ellipse
    /// * `start_angle` - Start angle in radians
    /// * `sweep_angle` - Sweep angle in radians
    /// * `use_center` - If true, draws a pie slice (connected to center)
    /// * `paint` - Paint style (fill or stroke)
    ///
    /// # Returns
    /// Tuple of (vertices, indices) ready for GPU upload
    pub(crate) fn tessellate_arc(
        &mut self,
        rect: Rect<f64>,
        start_angle: f32,
        sweep_angle: f32,
        use_center: bool,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        let center = rect.center();
        let rx_f64 = rect.max.x * 0.5 - rect.min.x * 0.5;
        let ry_f64 = rect.max.y * 0.5 - rect.min.y * 0.5;
        let (cx, cy, rx, ry) = (
            center.x as f32,
            center.y as f32,
            rx_f64 as f32,
            ry_f64 as f32,
        );
        if ![cx, cy, rx, ry, start_angle, sweep_angle]
            .into_iter()
            .all(f32::is_finite)
            || rx <= 0.0
            || ry <= 0.0
        {
            return Ok((&[], &[]));
        }
        let tau = std::f32::consts::TAU;
        let sweep_angle = sweep_angle.clamp(-tau, tau);

        let mut path_builder = Path::builder();

        // Handle near-zero sweep: emit a degenerate path (just the start point)
        if sweep_angle.abs() < 1e-6 {
            let start_x = center.x + rx_f64 * f64::from(start_angle.cos());
            let start_y = center.y + ry_f64 * f64::from(start_angle.sin());
            path_builder.begin(lyon::geom::point(start_x as f32, start_y as f32));
            path_builder.end(false);
            let path = path_builder.build();
            return if paint.style == flui_painting::paint::PaintStyle::Fill {
                self.tessellate_fill(&path, paint, FillRule::NonZero)
            } else {
                self.tessellate_stroke(&path, paint)
            };
        }

        // Build a lyon Arc and convert to cubic Bezier curves
        let arc = lyon::geom::Arc {
            center: lyon::geom::point(cx, cy),
            radii: lyon::geom::vector(rx, ry),
            start_angle: lyon::geom::Angle::radians(start_angle),
            sweep_angle: lyon::geom::Angle::radians(sweep_angle),
            x_rotation: lyon::geom::Angle::radians(0.0),
        };

        let arc_start = arc.from();

        if use_center {
            // Pie slice: start from center, line to arc start
            path_builder.begin(lyon::geom::point(cx, cy));
            path_builder.line_to(arc_start);
        } else {
            path_builder.begin(arc_start);
        }

        // Emit the arc as a series of cubic Bezier curves
        arc.for_each_cubic_bezier(&mut |cubic| {
            path_builder.cubic_bezier_to(cubic.ctrl1, cubic.ctrl2, cubic.to);
        });

        if use_center {
            // Pie slice: close back to center
            path_builder.line_to(lyon::geom::point(cx, cy));
            path_builder.close();
        } else {
            path_builder.end(false);
        }

        let path = path_builder.build();

        // Use fill or stroke based on paint style
        if paint.style == flui_painting::paint::PaintStyle::Fill {
            // Convex pie/arc segment: fill rule is moot; pass the FLUI default.
            self.tessellate_fill(&path, paint, FillRule::NonZero)
        } else {
            self.tessellate_stroke(&path, paint)
        }
    }

    /// Tessellate a double rounded rectangle (ring/border with inner cutout).
    ///
    /// `placed` is the two shapes' bounds through the grid (ADR-0425 §4): fitted, each shape
    /// is tessellated on its fitted rectangle with its recorded radii, so the ring's outer edge
    /// lands where a fill beside it ends and its inner edge where a box inset by the ring's
    /// width starts; not snapped, the shapes keep their recorded rectangles.
    ///
    /// Uses the zero-allocation two-contour `EvenOdd` path when `inner` lies
    /// completely inside `outer`, and falls back to exact boolean subtraction
    /// (`PathOp::Difference`) when `inner` protrudes past `outer`'s edges or corner arcs.
    pub(crate) fn tessellate_drrect(
        &mut self,
        outer: &RRect,
        inner: &RRect,
        placed: std::result::Result<(Fitted, Fitted), NotSnapped>,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        let (outer, inner) = match placed {
            Ok((fitted_outer, fitted_inner)) => (
                RRect {
                    rect: fitted_outer.local(),
                    ..*outer
                },
                RRect {
                    rect: fitted_inner.local(),
                    ..*inner
                },
            ),
            Err(_between_pixels) => (*outer, *inner),
        };
        let outer = clean_and_normalize_rrect(&outer);
        if !(outer.width() > 0.0 && outer.height() > 0.0) {
            self.geometry.vertices.clear();
            self.geometry.indices.clear();
            return Ok((&self.geometry.vertices, &self.geometry.indices));
        }
        let inner = clean_and_normalize_rrect(&inner);
        if is_plain_rect(&outer)
            && is_plain_rect(&inner)
            && inner.width() > 0.0
            && inner.height() > 0.0
            && rrect_strictly_nests(&outer, &inner)
        {
            // Two rectangle contours, the ring a stroke of a rectangle fits to: no path built.
            let events = rect_contour(outer.rect)
                .into_iter()
                .chain(rect_contour(inner.rect));
            return self.tessellate_fill_events(events, paint, FillRule::EvenOdd);
        }
        let outer_path = flui_painting::paint::Path::from_rrect(outer);
        if !(inner.width() > 0.0 && inner.height() > 0.0) {
            return self.tessellate_flui_path_fill(&outer_path, paint);
        }
        let inner_path = flui_painting::paint::Path::from_rrect(inner);
        if rrect_strictly_nests(&outer, &inner) {
            return self.tessellate_fill_events(
                LyonPathEvents::new(outer_path.commands())
                    .chain(LyonPathEvents::new(inner_path.commands())),
                paint,
                FillRule::EvenOdd,
            );
        }
        if let Some(diff) = outer_path.op(&inner_path, flui_painting::paint::PathOp::Difference) {
            return self.tessellate_flui_path_fill(&diff, paint);
        }
        Err(TessellationError::FillFailed(
            "drrect difference has non-finite geometry".to_owned(),
        ))
    }

    // ===== Additional methods for FramePainter =====

    /// Tessellate a rounded rectangle (`RRect`) through `flui_painting::paint::Path`
    /// so fill, stroke, and dashed-stroke share one cubic-arc contour builder.
    pub(crate) fn tessellate_rrect(
        &mut self,
        rrect: RRect,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        let fitted = clean_and_normalize_rrect(&rrect);
        if matches!(paint.style, flui_painting::paint::PaintStyle::Fill)
            && !(fitted.width() > 0.0 && fitted.height() > 0.0)
        {
            self.geometry.vertices.clear();
            self.geometry.indices.clear();
            return Ok((&self.geometry.vertices, &self.geometry.indices));
        }
        let flui_path = flui_painting::paint::Path::from_rrect(fitted);
        match paint.style {
            flui_painting::paint::PaintStyle::Fill => {
                self.tessellate_flui_path_fill(&flui_path, paint)
            }
            flui_painting::paint::PaintStyle::Stroke => {
                if let Some(ref dash) = paint.dash_pattern {
                    self.tessellate_flui_path_dashed_stroke(&flui_path, paint, dash)
                } else {
                    self.tessellate_flui_path_stroke(&flui_path, paint)
                }
            }
        }
    }

    /// Tessellate a stroked rectangle without allocating an intermediate `lyon::Path`.
    ///
    /// The stroke is drawn between pixels: `route` is why its ink did not go through the grid
    /// as a ring (ADR-0425 §4), the shape of a join or a dash among the reasons.
    pub(crate) fn tessellate_rect_stroke(
        &mut self,
        rect: Rect<f64>,
        paint: &Paint,
        route: NotSnapped,
    ) -> Result<(&[Vertex], &[u32])> {
        let _ = route;
        let events = rect_contour(rect);
        if let Some(ref dash) = paint.dash_pattern {
            return self.tessellate_dashed_stroke_events(|| events.into_iter(), paint, dash);
        }
        self.tessellate_stroke_events(events, paint)
    }

    /// Tessellate a line without allocating an intermediate `lyon::Path` for solid strokes.
    pub(crate) fn tessellate_line(
        &mut self,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        #[cfg(debug_assertions)]
        tracing::trace!(
            "Tessellator::tessellate_line: p1={:?}, p2={:?}, stroke_width={}",
            p1,
            p2,
            paint.stroke_width
        );

        let a = lyon::geom::point(p1.x as f32, p1.y as f32);
        let b = lyon::geom::point(p2.x as f32, p2.y as f32);
        let events = [
            lyon::path::PathEvent::Begin { at: a },
            lyon::path::PathEvent::Line { from: a, to: b },
            lyon::path::PathEvent::End {
                last: b,
                first: a,
                close: false,
            },
        ];
        let result = if let Some(ref dash) = paint.dash_pattern {
            self.tessellate_dashed_stroke_events(|| events.into_iter(), paint, dash)
        } else {
            self.tessellate_stroke_events(events, paint)
        };

        #[cfg(debug_assertions)]
        match &result {
            Ok((verts, inds)) => tracing::trace!(
                "Tessellator::tessellate_line: SUCCESS - {} vertices, {} indices",
                verts.len(),
                inds.len()
            ),
            Err(e) => tracing::error!("Tessellator::tessellate_line: FAILED - {}", e),
        }

        result
    }

    /// Tessellate a FLUI Path (filled), honoring the path's own fill rule.
    pub(crate) fn tessellate_flui_path_fill(
        &mut self,
        flui_path: &flui_painting::paint::Path,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        if self.try_tessellate_convex_fill(LyonPathEvents::new(flui_path.commands()), paint) {
            return Ok((&self.geometry.vertices, &self.geometry.indices));
        }
        self.tessellate_fill_events(
            LyonPathEvents::new(flui_path.commands()),
            paint,
            fill_rule_for(flui_path.fill_type()),
        )
    }

    /// Tessellate a FLUI Path (stroked)
    pub(crate) fn tessellate_flui_path_stroke(
        &mut self,
        flui_path: &flui_painting::paint::Path,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        self.tessellate_stroke_events(LyonPathEvents::new(flui_path.commands()), paint)
    }

    /// Tessellate a FLUI Path with a dash pattern (stroked).
    pub(crate) fn tessellate_flui_path_dashed_stroke(
        &mut self,
        flui_path: &flui_painting::paint::Path,
        paint: &Paint,
        dash_pattern: &flui_painting::paint::DashPattern,
    ) -> Result<(&[Vertex], &[u32])> {
        self.tessellate_dashed_stroke_events(
            || LyonPathEvents::new(flui_path.commands()),
            paint,
            dash_pattern,
        )
    }

    fn tessellate_dashed_stroke_events<I, F>(
        &mut self,
        make_events: F,
        paint: &Paint,
        dash_pattern: &flui_painting::paint::DashPattern,
    ) -> Result<(&[Vertex], &[u32])>
    where
        I: Iterator<Item = lyon::path::PathEvent>,
        F: Fn() -> I,
    {
        if !paint.stroke_width.is_finite() {
            return Ok((&[], &[]));
        }
        let cut = self.dash.cut(
            make_events(),
            dash_pattern,
            paint.stroke_cap,
            self.fill_tolerance(),
        )?;
        if let dash::Cut::Solid(reason) = cut {
            self.dashed_strokes_drawn_solid = self.dashed_strokes_drawn_solid.saturating_add(1);
            tracing::debug!(
                ?reason,
                intervals = dash_pattern.intervals.len(),
                "a dashed stroke draws solid"
            );
            return self.tessellate_stroke_events(make_events(), paint);
        }
        let options = self.stroke_options(paint)?;

        self.geometry.vertices.clear();
        self.geometry.indices.clear();
        #[cfg(test)]
        {
            self.lyon_calls += 1;
        }
        // Every dash is a subpath of one event stream: one call strokes them.
        self.stroke_tessellator
            .tessellate(
                self.dash.events().iter().copied(),
                &options,
                &mut BuffersBuilder::new(
                    &mut self.geometry,
                    StrokeVertexConstructor { color: paint.color },
                ),
            )
            .map_err(|e| TessellationError::StrokeFailed(e.to_string()))?;

        Ok(self.finite_geometry())
    }
}

/// Stack-allocated zero-allocation adapter from [`flui_painting::paint::PathCommand`]
/// streams to `lyon::path::PathEvent` streams (ADR-0098 §2, §7).
#[derive(Clone)]
struct LyonPathEvents<I> {
    commands: I,
    pending: Option<lyon::path::PathEvent>,
    pen: lyon::math::Point,
    contour_start: lyon::math::Point,
    has_begun: bool,
}

impl<I> LyonPathEvents<I> {
    fn new(commands: I) -> Self {
        let origin = lyon::geom::point(0.0_f32, 0.0);
        Self {
            commands,
            pending: None,
            pen: origin,
            contour_start: origin,
            has_begun: false,
        }
    }
}

impl<I> Iterator for LyonPathEvents<I>
where
    I: Iterator<Item = flui_painting::paint::PathCommand>,
{
    type Item = lyon::path::PathEvent;

    fn next(&mut self) -> Option<Self::Item> {
        use flui_painting::paint::PathCommand;
        use lyon::path::PathEvent;

        let lyon_point = |p: Point<f64>| lyon::geom::point(p.x as f32, p.y as f32);

        if let Some(ev) = self.pending.take() {
            return Some(ev);
        }

        for command in self.commands.by_ref() {
            match command {
                PathCommand::MoveTo(point) => {
                    let next_pt = lyon_point(point);
                    if self.has_begun {
                        let end_ev = PathEvent::End {
                            last: self.pen,
                            first: self.contour_start,
                            close: false,
                        };
                        self.pen = next_pt;
                        self.contour_start = next_pt;
                        self.pending = Some(PathEvent::Begin { at: next_pt });
                        return Some(end_ev);
                    }
                    self.pen = next_pt;
                    self.contour_start = next_pt;
                    self.has_begun = true;
                    return Some(PathEvent::Begin { at: next_pt });
                }
                PathCommand::LineTo(point) => {
                    let to = lyon_point(point);
                    let from = self.pen;
                    self.pen = to;
                    let line_ev = PathEvent::Line { from, to };
                    if !self.has_begun {
                        self.contour_start = from;
                        self.has_begun = true;
                        self.pending = Some(line_ev);
                        return Some(PathEvent::Begin { at: from });
                    }
                    return Some(line_ev);
                }
                PathCommand::QuadraticTo(control, end) => {
                    let ctrl = lyon_point(control);
                    let to = lyon_point(end);
                    let from = self.pen;
                    self.pen = to;
                    let quad_ev = PathEvent::Quadratic { from, ctrl, to };
                    if !self.has_begun {
                        self.contour_start = from;
                        self.has_begun = true;
                        self.pending = Some(quad_ev);
                        return Some(PathEvent::Begin { at: from });
                    }
                    return Some(quad_ev);
                }
                PathCommand::CubicTo(control1, control2, end) => {
                    let ctrl1 = lyon_point(control1);
                    let ctrl2 = lyon_point(control2);
                    let to = lyon_point(end);
                    let from = self.pen;
                    self.pen = to;
                    let cubic_ev = PathEvent::Cubic {
                        from,
                        ctrl1,
                        ctrl2,
                        to,
                    };
                    if !self.has_begun {
                        self.contour_start = from;
                        self.has_begun = true;
                        self.pending = Some(cubic_ev);
                        return Some(PathEvent::Begin { at: from });
                    }
                    return Some(cubic_ev);
                }
                PathCommand::Close => {
                    if self.has_begun {
                        self.has_begun = false;
                        let last = self.pen;
                        let first = self.contour_start;
                        self.pen = first;
                        return Some(PathEvent::End {
                            last,
                            first,
                            close: true,
                        });
                    }
                    self.pen = self.contour_start;
                }
            }
        }

        if self.has_begun {
            self.has_begun = false;
            return Some(PathEvent::End {
                last: self.pen,
                first: self.contour_start,
                close: false,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::geometry::Point;
    use flui_painting::{paint::Paint, styling::Color};

    #[test]
    fn hairline_stroke_width_scales_inversely_with_ctm_scale() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(2.0);
        let paint = Paint::stroke(Color::WHITE, 0.0);

        let (vertices, indices) = tessellator
            .tessellate_line(Point::new(0.0, 10.0), Point::new(20.0, 10.0), &paint)
            .expect("hairline stroke tessellates");
        assert!(!vertices.is_empty());
        assert_ne!(indices, &[] as &[u32]);

        let min_y = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        // At 2x scale, a 1-device-pixel hairline is 0.5 logical px thick in local space.
        assert!(
            ((max_y - min_y) - 0.5).abs() < 1e-4,
            "expected 0.5 logical width for 2x hairline, got {}",
            max_y - min_y
        );
    }

    #[test]
    fn dashed_stroke_caps_emitted_segments_and_falls_back_to_solid_stroke() {
        let mut tessellator = Tessellator::new();
        let dash = flui_painting::paint::DashPattern::new(vec![0.01, 0.01], 0.0);
        let mut paint = Paint::stroke(Color::WHITE, 2.0);
        paint.dash_pattern = Some(dash.clone());
        let mut path = flui_painting::paint::Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(100_000.0, 0.0));

        let (vertices, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&path, &paint, &dash)
            .expect("excessive dash count falls back to solid stroke");
        assert!(!vertices.is_empty());
        assert_ne!(indices, &[] as &[u32]);
        assert!(
            tessellator.dash.events().is_empty(),
            "the cut past MAX_DASH_SEGMENTS keeps no dash"
        );
        assert_eq!(tessellator.take_dashed_strokes_drawn_solid(), 1);
    }

    /// A straight path of `length` along x at y = 0.
    fn straight(length: f64) -> flui_painting::paint::Path {
        let mut path = flui_painting::paint::Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(length, 0.0));
        path
    }

    /// Dashes `path` with `intervals` from phase 0 under `cap` at width 4.
    fn dashed(
        tessellator: &mut Tessellator,
        path: &flui_painting::paint::Path,
        intervals: Vec<f64>,
        cap: flui_painting::paint::StrokeCap,
    ) -> (Vec<Vertex>, Vec<u32>) {
        let mut paint = Paint::stroke(Color::WHITE, 4.0).with_dash(intervals, 0.0);
        paint.stroke_cap = cap;
        let dash = paint.dash_pattern.clone().expect("a dashed paint");
        let (vertices, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(path, &paint, &dash)
            .expect("a dashed stroke tessellates");
        (vertices.to_vec(), indices.to_vec())
    }

    /// A pattern with a negative, non-finite or no interval, or one summing
    /// to zero, draws solid and is counted; a zero interval among positive
    /// ones is a dot under a round cap and nothing under a butt one, as SVG
    /// and Skia draw it.
    #[test]
    fn a_dash_pattern_with_zero_negative_or_non_finite_entries() {
        use flui_painting::paint::StrokeCap;

        let mut tessellator = Tessellator::new();
        let line = straight(40.0);
        for intervals in [
            vec![-5.0, 10.0],
            vec![f64::NAN, 5.0],
            vec![f64::INFINITY, 5.0],
            vec![5.0, f64::NEG_INFINITY],
            vec![0.0, 0.0],
            vec![],
            vec![f64::MAX, f64::MAX],
        ] {
            let (vertices, indices) =
                dashed(&mut tessellator, &line, intervals.clone(), StrokeCap::Butt);
            assert!(
                mesh_covers_point(&vertices, &indices, [5.0, 0.0])
                    && mesh_covers_point(&vertices, &indices, [15.0, 0.0])
                    && mesh_covers_point(&vertices, &indices, [35.0, 0.0]),
                "{intervals:?} draws solid"
            );
            assert_eq!(
                tessellator.take_dashed_strokes_drawn_solid(),
                1,
                "{intervals:?} is counted"
            );
        }

        // Dots every 10 under a round cap: one disc of radius 2 at each,
        // including the trailing endpoint dot at x = 40.0.
        let (vertices, indices) =
            dashed(&mut tessellator, &line, vec![0.0, 10.0], StrokeCap::Round);
        for x in [0.0, 10.0, 20.0, 30.0, 40.0] {
            assert!(
                mesh_covers_point(&vertices, &indices, [x + 1.5, 0.0])
                    && mesh_covers_point(&vertices, &indices, [x, 1.5]),
                "a round dot at {x}"
            );
            if x < 40.0 {
                assert!(!mesh_covers_point(&vertices, &indices, [x + 5.0, 0.0]));
            }
        }
        // A zero-length contour (`MoveTo(p); LineTo(p)`) draws its cap dot too.
        let mut point_contour = flui_painting::paint::Path::new();
        point_contour.move_to(Point::new(12.0, 8.0));
        point_contour.line_to(Point::new(12.0, 8.0));
        let (dot_v, dot_i) = dashed(
            &mut tessellator,
            &point_contour,
            vec![10.0, 5.0],
            StrokeCap::Round,
        );
        assert!(
            mesh_covers_point(&dot_v, &dot_i, [13.5, 8.0]),
            "zero-length contour draws a round cap dot"
        );
        let (_, butt_dot_i) = dashed(
            &mut tessellator,
            &point_contour,
            vec![10.0, 5.0],
            StrokeCap::Butt,
        );
        assert!(
            butt_dot_i.is_empty(),
            "a zero-length contour under a butt cap draws nothing"
        );

        let (_, indices) = dashed(&mut tessellator, &line, vec![0.0, 10.0], StrokeCap::Butt);
        assert!(
            indices.is_empty(),
            "a zero dash under a butt cap is nothing"
        );
        // A zero gap keeps the subpath continuous across a corner so the corner
        // takes its miter join instead of two butt caps.
        let mut corner = flui_painting::paint::Path::new();
        corner.move_to(Point::new(0.0, 0.0));
        corner.line_to(Point::new(5.0, 0.0));
        corner.line_to(Point::new(5.0, 5.0));
        let (vertices, indices) =
            dashed(&mut tessellator, &corner, vec![5.0, 0.0], StrokeCap::Butt);
        assert!(
            mesh_covers_point(&vertices, &indices, [6.5, -1.5]),
            "zero gap keeps the subpath continuous across the miter corner"
        );
        assert_eq!(tessellator.take_dashed_strokes_drawn_solid(), 0);

        // Figure-8 closed contour returning to `contour_start` mid-contour and
        // ending in a gap must not miter-join the start seam.
        let mut figure_eight = flui_painting::paint::Path::new();
        figure_eight.move_to(Point::new(0.0, 0.0));
        figure_eight.line_to(Point::new(10.0, 0.0));
        figure_eight.line_to(Point::new(10.0, 10.0));
        figure_eight.line_to(Point::new(0.0, 10.0));
        figure_eight.line_to(Point::new(0.0, 0.0));
        figure_eight.line_to(Point::new(-10.0, 0.0));
        figure_eight.line_to(Point::new(-10.0, -10.0));
        figure_eight.line_to(Point::new(0.0, -10.0));
        figure_eight.close();
        let (fig_v, fig_i) = dashed(
            &mut tessellator,
            &figure_eight,
            vec![40.0, 40.0],
            StrokeCap::Butt,
        );
        assert!(
            !mesh_covers_point(&fig_v, &fig_i, [-5.0, 0.0]),
            "second loop is in the 40-unit gap"
        );
        assert!(
            !mesh_covers_point(&fig_v, &fig_i, [-1.5, -1.5]),
            "start seam stays uncapped/unjoined across a trailing gap"
        );
    }

    /// A square dot is turned to the path: on a diagonal it covers the
    /// corners of its turned square, not those of an axis-aligned one.
    #[test]
    fn a_square_dot_is_turned_to_the_path() {
        use flui_painting::paint::StrokeCap;

        let mut tessellator = Tessellator::new();
        let mut diagonal = flui_painting::paint::Path::new();
        diagonal.move_to(Point::new(0.0, 0.0));
        diagonal.line_to(Point::new(40.0, 40.0));
        let step = 10.0 * std::f64::consts::SQRT_2;
        let (vertices, indices) = dashed(
            &mut tessellator,
            &diagonal,
            vec![0.0, step],
            StrokeCap::Square,
        );
        // The dot at (10, 10), a square of side 4 turned 45 degrees.
        assert!(mesh_covers_point(&vertices, &indices, [12.6, 10.0]));
        assert!(!mesh_covers_point(&vertices, &indices, [11.8, 11.8]));
    }

    /// Each contour starts the pattern again, as Skia and the HTML canvas
    /// do: a contour after one that ended in a gap starts on a dash.
    #[test]
    fn each_contour_starts_the_dash_pattern_again() {
        use flui_painting::paint::StrokeCap;

        let mut tessellator = Tessellator::new();
        let mut path = straight(15.0);
        path.move_to(Point::new(0.0, 20.0));
        path.line_to(Point::new(40.0, 20.0));
        let (vertices, indices) =
            dashed(&mut tessellator, &path, vec![10.0, 10.0], StrokeCap::Butt);
        assert!(
            mesh_covers_point(&vertices, &indices, [2.0, 20.0]),
            "the second contour continues the first's gap"
        );
        assert!(!mesh_covers_point(&vertices, &indices, [12.0, 0.0]));
        assert!(!mesh_covers_point(&vertices, &indices, [12.0, 20.0]));
    }

    /// Every dash of a stroke is one subpath of one lyon call.
    #[test]
    fn every_dash_of_a_stroke_is_stroked_in_one_call() {
        use flui_painting::paint::StrokeCap;

        let mut tessellator = Tessellator::new();
        let before = tessellator.lyon_calls();
        let (vertices, indices) = dashed(
            &mut tessellator,
            &straight(200.0),
            vec![5.0, 5.0],
            StrokeCap::Butt,
        );
        assert_eq!(tessellator.lyon_calls() - before, 1);
        for dash in 0..20 {
            let x = f32::from(u8::try_from(dash).expect("a small count")) * 10.0;
            assert!(mesh_covers_point(&vertices, &indices, [x + 2.5, 0.0]));
            assert!(!mesh_covers_point(&vertices, &indices, [x + 7.5, 0.0]));
        }
    }

    /// A dash of a curve lies on the curve: inside each dash, the points a
    /// quarter unit inside the stroke's two edges are covered and those a
    /// quarter unit outside are not, on both the convex and the concave side.
    /// A walk that flattened the curve at half a unit cut its dashes as
    /// chords, whose edges stand up to that far inside the convex edge and
    /// outside the concave one.
    #[test]
    fn a_dash_of_a_curve_lies_on_the_curve() {
        use flui_painting::paint::StrokeCap;

        let points = [(0.0, 0.0), (40.0, 60.0), (80.0, -60.0), (120.0, 0.0)];
        let mut path = flui_painting::paint::Path::new();
        path.move_to(Point::new(points[0].0, points[0].1));
        path.cubic_to(
            Point::new(points[1].0, points[1].1),
            Point::new(points[2].0, points[2].1),
            Point::new(points[3].0, points[3].1),
        );
        // The curve's point and unit normal at `t`.
        let at = |t: f64| {
            let u = 1.0 - t;
            let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            let slopes = [
                -3.0 * u * u,
                3.0 * u * (u - 2.0 * t),
                3.0 * t * (2.0 * u - t),
                3.0 * t * t,
            ];
            let (mut x, mut y, mut dx, mut dy) = (0.0, 0.0, 0.0, 0.0);
            for (index, (px, py)) in points.into_iter().enumerate() {
                x += weights[index] * px;
                y += weights[index] * py;
                dx += slopes[index] * px;
                dy += slopes[index] * py;
            }
            let length = dx.hypot(dy);
            ((x, y), (-dy / length, dx / length))
        };
        let width = 24.0_f64;
        let mut tessellator = Tessellator::new();
        let mut paint = Paint::stroke(Color::WHITE, width).with_dash(vec![9.0, 6.0], 0.0);
        paint.stroke_cap = StrokeCap::Butt;
        let dash = paint.dash_pattern.clone().expect("a dashed paint");
        let (vertices, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&path, &paint, &dash)
            .expect("a dashed cubic tessellates");
        let (vertices, indices) = (vertices.to_vec(), indices.to_vec());

        let steps = 40_000;
        let length: f64 = (1..=steps)
            .map(|index| {
                let (a, b) = (
                    at(f64::from(index - 1) / f64::from(steps)).0,
                    at(f64::from(index) / f64::from(steps)).0,
                );
                (b.0 - a.0).hypot(b.1 - a.1)
            })
            .sum();
        let mut arc = 0.0;
        let mut previous = at(0.0).0;
        let mut checked = 0;
        for step in 1..=steps {
            let ((x, y), (nx, ny)) = at(f64::from(step) / f64::from(steps));
            arc += (x - previous.0).hypot(y - previous.1);
            previous = (x, y);
            // One unit inside each dash and the path, clear of the butt ends,
            // which lyon cuts across its last chord rather than the tangent.
            if step % 40 != 0 || !(1.0..8.0).contains(&(arc % 15.0)) || arc > length - 1.0 {
                continue;
            }
            checked += 1;
            for side in [-1.0, 1.0] {
                let point = |offset: f64| {
                    [
                        (x + side * nx * offset) as f32,
                        (y + side * ny * offset) as f32,
                    ]
                };
                assert!(
                    mesh_covers_point(&vertices, &indices, point(width / 2.0 - 0.25)),
                    "the dash at arc {arc:.2} falls short of its edge on side {side}"
                );
                assert!(
                    !mesh_covers_point(&vertices, &indices, point(width / 2.0 + 0.25)),
                    "the dash at arc {arc:.2} reaches past its edge on side {side}"
                );
            }
        }
        assert!(checked > 100, "{checked} points of the dashes checked");
    }

    #[test]
    fn drrect_cubic_corner_arcs_stay_within_subpixel_circle_tolerance() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        let outer = RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 100.0, 100.0), 40.0);
        let inner = RRect::from_rect_circular(Rect::from_xywh(10.0, 10.0, 80.0, 80.0), 30.0);
        let (verts, indices) = tessellator
            .tessellate_drrect(
                &outer,
                &inner,
                Err(NotSnapped::Grid),
                &Paint::fill(Color::WHITE),
            )
            .expect("tessellate drrect");
        assert_ne!(indices, &[] as &[u32]);

        // Every corner vertex in the top-left quadrant (`x < 39.5 && y < 39.5`) lies on either
        // the outer radius-40 arc or inner radius-30 arc centered at `(40, 40)`.
        let mut saw_outer_diagonal = false;
        for v in verts {
            let [x, y] = v.position;
            if x < 39.5 && y < 39.5 {
                let dist = (x - 40.0).hypot(y - 40.0);
                let err_outer = (dist - 40.0).abs();
                let err_inner = (dist - 30.0).abs();
                if err_outer < err_inner && x < 20.0 && y < 20.0 {
                    saw_outer_diagonal = true;
                }
                assert!(
                    err_outer.min(err_inner) < 0.25,
                    "corner vertex ({x}, {y}) deviated from true circle (dist={dist})"
                );
            }
        }
        assert!(saw_outer_diagonal, "expected outer corner arc vertices");
        assert!(
            !mesh_covers_point(verts, indices, [50.0, 50.0]),
            "inner cutout center (50, 50) must not be covered by any triangle"
        );
    }

    fn mesh_covers_point(verts: &[Vertex], indices: &[u32], p: [f32; 2]) -> bool {
        let cross = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        for &[i0, i1, i2] in indices.as_chunks::<3>().0 {
            let a = verts[i0 as usize].position;
            let b = verts[i1 as usize].position;
            let c = verts[i2 as usize].position;
            let d1 = cross(p, a, b);
            let d2 = cross(p, b, c);
            let d3 = cross(p, c, a);
            let has_neg = (d1 < -1e-4) || (d2 < -1e-4) || (d3 < -1e-4);
            let has_pos = (d1 > 1e-4) || (d2 > 1e-4) || (d3 > 1e-4);
            if !(has_neg && has_pos) && cross(a, b, c).abs() > 1e-5 {
                return true;
            }
        }
        false
    }

    #[test]
    fn drrect_subtracts_exposed_inner_corner_outside_outer_arc() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        let outer = RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0), 400.0);
        let inner = RRect::from_rect_circular(Rect::from_xywh(105.0, 105.0, 200.0, 200.0), 0.0);
        let (verts, indices) = tessellator
            .tessellate_drrect(
                &outer,
                &inner,
                Err(NotSnapped::Grid),
                &Paint::fill(Color::WHITE),
            )
            .expect("tessellate non-nested drrect");
        assert_ne!(indices, &[] as &[u32]);
        // `(110, 110)` is outside `outer`'s r=400 corner (`hypot(290, 290) = 410.1 > 400`)
        // and inside `inner` (`[105..305]^2`), so `outer \ inner` must exclude it.
        assert!(
            !mesh_covers_point(verts, indices, [110.0, 110.0]),
            "exposed inner corner (110, 110) outside outer arc must not be filled"
        );
        // `(500, 500)` is inside `outer` and outside `inner`, so it must be filled.
        assert!(
            mesh_covers_point(verts, indices, [500.0, 500.0]),
            "interior point (500, 500) outside inner cutout must be filled"
        );
    }

    #[test]
    fn short_dash_interval_below_f32_ulp_keeps_stroke_alive() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        let mut paint = Paint::stroke(Color::WHITE, 2.0);
        paint.dash_pattern = Some(flui_painting::paint::DashPattern::new(
            vec![8.0, (2.0_f64).powi(-22)],
            0.0,
        ));
        let (verts, indices) = tessellator
            .tessellate_rect_stroke(
                Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
                &paint,
                NotSnapped::Grid,
            )
            .expect("short dash interval must not fail stroke tessellation");
        assert!(!verts.is_empty() && !indices.is_empty());
    }

    #[test]
    fn zero_width_stroked_rrect_still_emits_stroke_geometry() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        let rrect = RRect::from_rect_circular(Rect::from_xywh(10.0, 10.0, 0.0, 30.0), 4.0);
        let (_, fill_indices) = tessellator
            .tessellate_rrect(rrect, &Paint::fill(Color::WHITE))
            .expect("zero-width fill");
        assert_eq!(fill_indices.len(), 0);
        let (_, stroke_indices) = tessellator
            .tessellate_rrect(rrect, &Paint::stroke(Color::WHITE, 4.0))
            .expect("zero-width stroke");
        assert!(
            !stroke_indices.is_empty(),
            "zero-width stroked RRect must still emit vertical edge stroke geometry"
        );
    }

    #[test]
    fn sub_ulp_trailing_dash_on_closed_rect_does_not_splice_across_interior() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        let mut paint = Paint::stroke(Color::WHITE, 2.0);
        // Perimeter of `40 x 40` is `160.0`: `[10.0, 70.0 - 2e-7]` places Dash 0 on top-left,
        // Dash 1 on bottom-right, and a `4e-7` sub-f32-ULP Dash 2 at the `(10, 10)` closing seam.
        paint.dash_pattern = Some(flui_painting::paint::DashPattern::new(
            vec![10.0, 70.0 - 2e-7],
            0.0,
        ));
        let (verts, indices) = tessellator
            .tessellate_rect_stroke(
                Rect::from_xywh(10.0, 10.0, 40.0, 40.0),
                &paint,
                NotSnapped::Grid,
            )
            .expect("sub-ULP seam dash");
        assert_ne!(indices, &[] as &[u32]);
        assert!(
            !mesh_covers_point(verts, indices, [30.0, 30.0]),
            "sub-ULP closing dash must not splice opposite-corner dashes across interior (30, 30)"
        );
    }

    #[test]
    fn tessellate_rrect_cleans_negative_corner_before_normalizing() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        let neg_rrect = RRect::from_rect_and_corners(
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            flui_foundation::geometry::Radius::circular(-30.0),
            flui_foundation::geometry::Radius::circular(20.0),
            flui_foundation::geometry::Radius::circular(20.0),
            flui_foundation::geometry::Radius::circular(20.0),
        );
        let (verts, indices) = tessellator
            .tessellate_rrect(neg_rrect, &Paint::fill(Color::WHITE))
            .expect("tessellate rrect with negative TL");
        // `TL` is sharp `(0, 0)` (covers `(2, 2)`), while `TR = 20` excludes `(98, 2)`.
        assert!(mesh_covers_point(verts, indices, [2.0, 2.0]));
        assert!(!mesh_covers_point(verts, indices, [98.0, 2.0]));
    }

    #[test]
    fn dash_walker_advances_past_f32_mantissa_limit_and_refuses_f64_stall() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);

        let mut f32_limit_path = flui_painting::paint::Path::new();
        f32_limit_path.move_to(Point::new(0.0, 0.0));
        f32_limit_path.line_to(Point::new(30_000_000.0, 0.0));
        let f32_limit_dash =
            flui_painting::paint::DashPattern::new(vec![16_777_216.0, 1.0, 100.0, 1.0], 0.0);
        let f32_limit_paint =
            Paint::stroke(Color::WHITE, 2.0).with_dash(vec![16_777_216.0, 1.0, 100.0, 1.0], 0.0);
        let (_, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&f32_limit_path, &f32_limit_paint, &f32_limit_dash)
            .expect("2^24 + 1.0 advances cleanly in f64 walker");
        assert_ne!(indices, &[] as &[u32]);

        let mut f64_stall_path = flui_painting::paint::Path::new();
        f64_stall_path.move_to(Point::new(0.0, 0.0));
        f64_stall_path.line_to(Point::new(20_000_000_000_000_000.0, 0.0));
        let f64_stall_dash = flui_painting::paint::DashPattern::new(
            vec![9_007_199_254_740_992.0, 1.0, 1.0, 1.0],
            0.0,
        );
        let f64_stall_paint = Paint::stroke(Color::WHITE, 2.0)
            .with_dash(vec![9_007_199_254_740_992.0, 1.0, 1.0, 1.0], 0.0);
        assert!(
            tessellator
                .tessellate_flui_path_dashed_stroke(
                    &f64_stall_path,
                    &f64_stall_paint,
                    &f64_stall_dash,
                )
                .is_err(),
            "2^53 + 1.0 stall must refuse the stroke"
        );
    }

    #[test]
    fn sub_ulp_tiny_dash_cycle_bounds_transitions_and_falls_back_to_solid() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);
        // At `x0 = 2^27`, the `f32` ULP is `16.0` and the single rounding midpoint
        // `x0 + 8.0` lands inside a gap (`phase = 1.5 * step`), so zero `drawing`
        // subpaths are emitted across all `32,768` transitions unless
        // `MAX_DASH_INTERVAL_TRANSITIONS` triggers the solid-stroke fallback.
        let x0 = 134_217_728.0;
        let step = (2.0_f64).powi(-11);
        let dash = flui_painting::paint::DashPattern::new(vec![step, step], 1.5 * step);
        let paint = Paint::stroke(Color::WHITE, 4.0).with_dash(vec![step, step], 1.5 * step);
        let mut line = flui_painting::paint::Path::new();
        line.move_to(Point::new(x0, 10.0));
        line.line_to(Point::new(x0 + 16.0, 10.0));
        let (verts, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&line, &paint, &dash)
            .expect("tiny zero-footprint dash cycle falls back to solid stroke");
        assert_ne!(indices, &[] as &[u32]);
        assert!(mesh_covers_point(verts, indices, [(x0 + 8.0) as f32, 10.0]));
    }

    #[test]
    fn dash_phase_normalization_handles_boundary_rounding_nan_wrap_and_stall() {
        let mut tessellator = Tessellator::new();
        tessellator.set_max_scale(1.0);

        let mut unit = flui_painting::paint::Path::new();
        unit.move_to(Point::new(0.0, 0.0));
        unit.line_to(Point::new(1.0, 0.0));

        let mut short = flui_painting::paint::Path::new();
        short.move_to(Point::new(0.0, 0.0));
        short.line_to(Point::new(20.0, 0.0));

        // 1. Boundary rounding where `phase - consumed` rounds up to `remaining_in_interval`
        // must advance to the next interval instead of leaving `remaining == 0.0`.
        let rounded_intervals = vec![
            6.0 * (2.0_f64).powi(-54),
            1.0 + 2.0 * f64::EPSILON,
            1.0,
            1.0,
        ];
        let rounded_phase = 1.0 + 3.0 * f64::EPSILON;
        let rounded_dash =
            flui_painting::paint::DashPattern::new(rounded_intervals.clone(), rounded_phase);
        let rounded_paint =
            Paint::stroke(Color::WHITE, 4.0).with_dash(rounded_intervals, rounded_phase);
        let (verts, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&unit, &rounded_paint, &rounded_dash)
            .expect("rounded phase boundary advances cleanly to next interval");
        assert_ne!(indices, &[] as &[u32]);
        assert!(mesh_covers_point(verts, indices, [0.5, 0.0]));

        // 2. Non-finite `phase` (`DashPattern::is_valid` checks intervals only) resets to `0.0`.
        let nan_dash = flui_painting::paint::DashPattern::new(vec![10.0, 10.0], f64::NAN);
        let nan_paint = Paint::stroke(Color::WHITE, 4.0).with_dash(vec![10.0, 10.0], f64::NAN);
        let (verts, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&short, &nan_paint, &nan_dash)
            .expect("non-finite phase normalizes to zero");
        assert_ne!(indices, &[] as &[u32]);
        assert!(mesh_covers_point(verts, indices, [5.0, 0.0]));

        // 3. Negative `phase` whose `+ cycle_length` rounds to `cycle_length` wraps to `0.0`.
        let wrap_intervals = vec![9_007_199_254_740_992.0, 1.0];
        let wrap_dash = flui_painting::paint::DashPattern::new(wrap_intervals.clone(), -0.25);
        let wrap_paint = Paint::stroke(Color::WHITE, 4.0).with_dash(wrap_intervals, -0.25);
        let (verts, indices) = tessellator
            .tessellate_flui_path_dashed_stroke(&short, &wrap_paint, &wrap_dash)
            .expect("negative sub-ULP phase wraps to cycle start");
        assert_ne!(indices, &[] as &[u32]);
        assert!(mesh_covers_point(verts, indices, [5.0, 0.0]));

        // 4. Stalled phase accumulation (`2^53 + 1.0 == 2^53` before reaching `phase`) refuses.
        let stall_intervals = vec![9_007_199_254_740_992.0, 1.0, 10.0, 10.0];
        let stall_phase = 9_007_199_254_740_996.0;
        let stall_dash =
            flui_painting::paint::DashPattern::new(stall_intervals.clone(), stall_phase);
        let stall_paint = Paint::stroke(Color::WHITE, 4.0).with_dash(stall_intervals, stall_phase);
        assert!(
            tessellator
                .tessellate_flui_path_dashed_stroke(&short, &stall_paint, &stall_dash)
                .is_err(),
            "stalled phase walk must refuse the stroke"
        );
    }

    #[test]
    fn non_finite_and_non_positive_inputs_return_empty_geometry() {
        let mut tessellator = Tessellator::new();
        let mut line = flui_painting::paint::Path::new();
        line.move_to(Point::new(0.0, 0.0));
        line.line_to(Point::new(20.0, 0.0));

        // Solid stroke with NaN / Inf width.
        for bad_width in [f64::NAN, f64::INFINITY] {
            let mut paint = Paint::stroke(Color::WHITE, 2.0);
            paint.stroke_width = bad_width;
            let (v, i) = tessellator
                .tessellate_line(Point::new(0.0, 0.0), Point::new(20.0, 0.0), &paint)
                .expect("non-finite solid stroke returns empty geometry");
            assert!(v.is_empty() && i.is_empty());

            // Dashed stroke with NaN / Inf width.
            let dash = flui_painting::paint::DashPattern::new(vec![4.0, 4.0], 0.0);
            let dashed_paint = paint.with_dash(vec![4.0, 4.0], 0.0);
            let (v, i) = tessellator
                .tessellate_flui_path_dashed_stroke(&line, &dashed_paint, &dash)
                .expect("non-finite dashed stroke returns empty geometry");
            assert!(v.is_empty() && i.is_empty());
        }

        // Circle with NaN or non-positive radius.
        let fill = Paint::fill(Color::WHITE);
        for bad_radius in [f32::NAN, 0.0, -5.0] {
            let (v, i) = tessellator
                .tessellate_circle(Point::new(10.0, 10.0), bad_radius, &fill)
                .expect("invalid circle radius returns empty geometry");
            assert!(v.is_empty() && i.is_empty());
        }

        // Ellipse with NaN or non-positive radii.
        for bad_radii in [
            Point::new(f64::NAN, 5.0),
            Point::new(5.0, 0.0),
            Point::new(-1.0, 5.0),
        ] {
            let (v, i) = tessellator
                .tessellate_ellipse(Point::new(10.0, 10.0), bad_radii, &fill)
                .expect("invalid ellipse radii return empty geometry");
            assert!(v.is_empty() && i.is_empty());
        }

        // Arc with unbounded finite sweep must clamp to [-TAU, TAU] without OOM.
        let arc_rect = Rect::from_xywh(0.0, 0.0, 40.0, 40.0);
        for huge_sweep in [1e9_f32, -1e9_f32] {
            let (v, i) = tessellator
                .tessellate_arc(arc_rect, 0.0, huge_sweep, true, &fill)
                .expect("clamped large sweep tessellates cleanly");
            assert!(!v.is_empty() && !i.is_empty());
            assert!(v.len() < 4096, "clamped sweep must stay bounded");
        }

        // Arc with non-finite angles or degenerate / inverted / overflowing rect returns empty.
        let stroke = Paint::stroke(Color::WHITE, 2.0);
        for (rect, start, sweep, paint) in [
            (arc_rect, 0.0, f32::INFINITY, &fill),
            (arc_rect, f32::NAN, 1.0, &fill),
            (Rect::from_xywh(0.0, 0.0, 0.0, 40.0), 0.0, 1.0, &stroke),
            (Rect::from_ltrb(40.0, 0.0, 0.0, 40.0), 0.0, 1.0, &stroke),
            (Rect::from_ltrb(-1e308, 0.0, 1e308, 40.0), 0.0, 1.0, &fill),
        ] {
            let (v, i) = tessellator
                .tessellate_arc(rect, start, sweep, false, paint)
                .expect("invalid arc returns empty geometry");
            assert!(v.is_empty() && i.is_empty());
        }
    }

    /// Lyon works in `f32`: a stroke width or a coordinate finite in `f64` but past `f32::MAX`
    /// comes back as infinite vertices, which draw nothing rather than reach the GPU. A path
    /// just inside the `f32` range keeps its mesh.
    #[test]
    fn geometry_past_the_f32_range_draws_nothing() {
        let mut tessellator = Tessellator::new();
        let corner = |far: f64| {
            let mut path = flui_painting::paint::Path::new();
            path.move_to(Point::new(0.0, 0.0));
            path.line_to(Point::new(far, 0.0));
            path.line_to(Point::new(20.0, 20.0));
            path.close();
            path
        };
        let empty =
            |(vertices, indices): (&[Vertex], &[u32])| vertices.is_empty() && indices.is_empty();

        for join in [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel] {
            let paint = Paint::stroke(Color::WHITE, 1e39).with_stroke_join(join);
            let mesh = tessellator
                .tessellate_flui_path_stroke(&corner(20.0), &paint)
                .expect("a width past f32 strokes to nothing");
            assert!(empty(mesh), "{join:?}: a width of 1e39 draws nothing");
        }
        let wide = Paint::stroke(Color::WHITE, 1e39);
        let dashed = wide.clone().with_dash(vec![4.0, 2.0], 0.0);
        let dash = dashed.dash_pattern.as_ref().expect("a valid dash pattern");
        let (from, to) = (Point::new(0.0, 0.0), Point::new(20.0, 0.0));
        let line = tessellator
            .tessellate_line(from, to, &wide)
            .expect("a width past f32 strokes a line to nothing");
        assert!(empty(line), "a line 1e39 wide draws nothing");
        let dashed_line = tessellator
            .tessellate_line(from, to, &dashed)
            .expect("a width past f32 dashes a line to nothing");
        assert!(empty(dashed_line), "a dashed line 1e39 wide draws nothing");
        let dashed_path = tessellator
            .tessellate_flui_path_dashed_stroke(&corner(20.0), &dashed, dash)
            .expect("a width past f32 dashes a path to nothing");
        assert!(empty(dashed_path), "a dashed path 1e39 wide draws nothing");
        for far in [1e39, -1e39] {
            let fill = tessellator
                .tessellate_flui_path_fill(&corner(far), &Paint::fill(Color::WHITE))
                .expect("a coordinate past f32 fills to nothing");
            assert!(empty(fill), "a fill reaching {far} draws nothing");
            let stroke = tessellator
                .tessellate_flui_path_stroke(&corner(far), &Paint::stroke(Color::WHITE, 2.0))
                .expect("a coordinate past f32 strokes to nothing");
            assert!(empty(stroke), "a stroke reaching {far} draws nothing");
        }

        let (vertices, indices) = tessellator
            .tessellate_flui_path_fill(&corner(3.0e38), &Paint::fill(Color::WHITE))
            .expect("a coordinate inside f32 fills");
        assert!(!indices.is_empty(), "a fill reaching 3e38 keeps its mesh");
        assert!(
            vertices
                .iter()
                .all(|vertex| vertex.position.iter().all(|c| c.is_finite()))
        );
    }

    /// A stroke far wider than its segments keeps the inner side of a join within half its
    /// width of the path: lyon 1.0.23 joins that side like the outer one when both edges are
    /// shorter than the width, where 1.0.22 put a vertex where the offset edges cross, outside
    /// the stroke (lyon#891, lyon#974).
    #[test]
    fn a_join_between_edges_shorter_than_the_width_stays_inside_the_stroke() {
        let mut tessellator = Tessellator::new();
        let corner = [(5.0_f32, 0.0_f32), (0.0, 0.0), (0.0, 5.0)];
        let mut path = flui_painting::paint::Path::new();
        path.move_to(Point::new(5.0, 0.0));
        path.line_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(0.0, 5.0));
        let distance_to_path = |[x, y]: [f32; 2]| {
            corner
                .windows(2)
                .map(|edge| {
                    let ((ax, ay), (bx, by)) = (edge[0], edge[1]);
                    let (dx, dy) = (bx - ax, by - ay);
                    let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                    (x - ax - t * dx).hypot(y - ay - t * dy)
                })
                .fold(f32::INFINITY, f32::min)
        };
        for cap in [StrokeCap::Butt, StrokeCap::Round] {
            for join in [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel] {
                let paint = Paint::stroke(Color::WHITE, 100.0)
                    .with_stroke_cap(cap)
                    .with_stroke_join(join);
                let (vertices, _) = tessellator
                    .tessellate_flui_path_stroke(&path, &paint)
                    .expect("a wide stroke tessellates");
                for vertex in vertices {
                    let [x, y] = vertex.position;
                    // The corner turns a right angle at the origin, its inner side towards
                    // (+x, +y): only the outer miter, √2 half widths out at (-50, -50), may
                    // reach past half the width.
                    let limit = if x > 0.0 && y > 0.0 {
                        50.5
                    } else {
                        50.0 * std::f32::consts::SQRT_2 + 0.5
                    };
                    let reach = distance_to_path(vertex.position);
                    assert!(
                        reach <= limit,
                        "{cap:?} {join:?}: vertex {:?} lies {reach} from the path, past {limit}",
                        vertex.position
                    );
                }
            }
        }
    }

    /// Single-subpath closed convex polygons take the triangle-fan fast path
    /// (0 lyon calls) with matching point coverage, while concave polygons and
    /// self-intersecting star polygons ({5/2} pentagrams) fall back to lyon.
    #[test]
    fn convex_polygon_fill_bypasses_lyon_and_rejects_concave_and_pentagram() {
        let mut tessellator = Tessellator::new();
        let paint = Paint::fill(Color::RED);

        // Convex pentagon (CCW)
        let mut convex = flui_painting::paint::Path::new();
        for i in 0..5_u32 {
            let a = f64::from(i) * std::f64::consts::TAU / 5.0;
            let pt = Point::new(50.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin());
            if i == 0 {
                convex.move_to(pt);
            } else {
                convex.line_to(pt);
            }
        }
        convex.close();

        let before = tessellator.lyon_calls();
        let (verts, idxs) = tessellator
            .tessellate_flui_path_fill(&convex, &paint)
            .expect("convex pentagon tessellates");
        assert_eq!(verts.len(), 5);
        assert_eq!(idxs.len(), 9);
        assert!(mesh_covers_point(verts, idxs, [50.0, 50.0]));
        assert!(!mesh_covers_point(verts, idxs, [5.0, 5.0]));
        assert_eq!(
            tessellator.lyon_calls() - before,
            0,
            "convex polygon must bypass lyon"
        );

        // Concave arrow
        let mut concave = flui_painting::paint::Path::new();
        concave.move_to(Point::new(0.0, 0.0));
        concave.line_to(Point::new(40.0, 0.0));
        concave.line_to(Point::new(20.0, 20.0));
        concave.line_to(Point::new(40.0, 40.0));
        concave.line_to(Point::new(0.0, 40.0));
        concave.close();
        let before = tessellator.lyon_calls();
        let _ = tessellator
            .tessellate_flui_path_fill(&concave, &paint)
            .expect("concave polygon tessellates");
        assert_eq!(
            tessellator.lyon_calls() - before,
            1,
            "concave polygon must fall back to lyon"
        );

        // Self-intersecting {5/2} pentagram (uniform cross-product sign, winding 2)
        let mut pentagram = flui_painting::paint::Path::new();
        for step in 0..5_u32 {
            let a = f64::from((step * 2) % 5) * std::f64::consts::TAU / 5.0;
            let pt = Point::new(50.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin());
            if step == 0 {
                pentagram.move_to(pt);
            } else {
                pentagram.line_to(pt);
            }
        }
        pentagram.close();
        pentagram.set_fill_type(flui_painting::paint::PathFillType::EvenOdd);
        let before = tessellator.lyon_calls();
        let _ = tessellator
            .tessellate_flui_path_fill(&pentagram, &paint)
            .expect("pentagram tessellates");
        assert_eq!(
            tessellator.lyon_calls() - before,
            1,
            "self-intersecting pentagram must fall back to lyon"
        );
    }
}
