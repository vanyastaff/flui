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

use crate::record::vertex::Vertex;

/// Finalize a contour without turning its closed on-dash seam into two caps.
fn finish_dashed_contour(
    paths: &mut Vec<Path>,
    current: &mut Option<lyon::path::BuilderWithAttributes>,
    started: &mut bool,
    contour_start: usize,
    join_seam: bool,
) {
    if *started && let Some(mut builder) = current.take() {
        builder.end(false);
        paths.push(builder.build());
    }
    *started = false;
    if !join_seam || paths.len() == contour_start {
        return;
    }
    let count = paths.len() - contour_start;
    let last = paths.pop().expect("BUG: a covered seam has a dash");
    let first = (count > 1).then(|| &paths[contour_start]);
    let mut builder = Path::builder_with_attributes(0);
    let mut begun = false;
    // Walk the final fragment through the seam into the first fragment. With
    // only one fragment the whole contour is covered and must be closed.
    for part in std::iter::once(&last).chain(first) {
        for event in part {
            match event {
                lyon::path::PathEvent::Begin { at } if !begun => {
                    builder.begin(at, &[]);
                    begun = true;
                }
                lyon::path::PathEvent::Line { to, .. } => {
                    builder.line_to(to, &[]);
                }
                _ => {}
            }
        }
    }
    builder.end(count == 1);
    let merged = builder.build();
    if count == 1 {
        paths.push(merged);
    } else {
        paths[contour_start] = merged;
    }
}

/// Maximum dash subpaths emitted for a single dashed stroke before falling back
/// to a solid stroke, bounding `Tessellator::scratch_dash_paths` memory.
const MAX_DASH_SEGMENTS: usize = 4_096;

/// Device-space chord-error budget for curve flattening, in device pixels.
///
/// Mirrors Impeller's `kCircleTolerance = 0.1f` (`impeller/tessellator/
/// tessellator.h`): a curve is subdivided until its chord deviates from the
/// true arc by at most this many *device* pixels. FLUI bakes the world
/// transform into vertices after tessellation (`shape.wgsl` has no model
/// matrix), so the local-space tolerance handed to lyon must be pre-divided by
/// the transform's scale to keep the device-space error constant — see
/// [`Tessellator::set_max_scale`].
const DEVICE_FILL_TOLERANCE: f32 = 0.1;

/// Device-space chord-error budget for the dashed-stroke walker's flattening
/// pass, in device pixels. Coarser than [`DEVICE_FILL_TOLERANCE`] because dash
/// placement only needs segment endpoints, not render-quality curvature.
const DEVICE_DASH_TOLERANCE: f32 = 0.5;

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

    /// Reusable scratch storage for normalized dash intervals.
    scratch_dash_intervals: Vec<f32>,

    /// Reusable scratch storage for dashed stroke sub-paths.
    scratch_dash_paths: Vec<Path>,

    /// Maximum basis length of the world transform's 2D linear part.
    ///
    /// The painter bakes the world transform into vertices *after*
    /// tessellation, so flattening tolerances are pre-divided by this scale to
    /// keep the device-space chord error constant regardless of the on-screen
    /// magnification (HiDPI root scale, user `Transform.scale`). Set via
    /// [`Self::set_max_scale`] immediately before each tessellation call;
    /// defaults to `1.0` (identity transform).
    max_scale: f32,
}

impl Default for Tessellator {
    fn default() -> Self {
        Self {
            fill_tessellator: FillTessellator::default(),
            stroke_tessellator: StrokeTessellator::default(),
            geometry: VertexBuffers::default(),
            scratch_dash_intervals: Vec::new(),
            scratch_dash_paths: Vec::new(),
            max_scale: 1.0,
        }
    }
}

impl Tessellator {
    /// Create a new tessellator
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Set the world-transform scale used to derive scale-aware flattening
    /// tolerances. `max_scale` is the maximum basis length of the transform's
    /// upper-left 2x2 (mirroring Impeller's `GetMaxBasisLengthXY`). The painter
    /// must call this immediately before tessellating so curves are subdivided
    /// finely enough at the magnification they will be drawn at.
    pub(crate) fn set_max_scale(&mut self, max_scale: f32) {
        // Guard against zero/NaN/negative collapsing the tolerance to infinity.
        self.max_scale = if max_scale.is_finite() && max_scale > f32::EPSILON {
            max_scale
        } else {
            1.0
        };
    }

    /// Local-space tolerance for fill/stroke flattening at the current scale.
    ///
    /// Equals the device-space budget divided by the world scale, so that after
    /// the painter bakes the transform the on-screen chord error stays at
    /// [`DEVICE_FILL_TOLERANCE`] device pixels.
    fn fill_tolerance(&self) -> f32 {
        DEVICE_FILL_TOLERANCE / self.max_scale
    }

    /// Local-space tolerance for the dashed-stroke walker at the current scale.
    fn dash_tolerance(&self) -> f32 {
        DEVICE_DASH_TOLERANCE / self.max_scale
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

        Ok((&self.geometry.vertices, &self.geometry.indices))
    }

    /// Tessellate a stroked path
    pub(crate) fn tessellate_stroke(
        &mut self,
        path: &Path,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        self.tessellate_stroke_events(path.iter(), paint)
    }

    fn tessellate_stroke_events(
        &mut self,
        events: impl IntoIterator<Item = lyon::path::PathEvent>,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        use lyon::tessellation::{LineCap, LineJoin};

        self.geometry.vertices.clear();
        self.geometry.indices.clear();

        // Extract stroke info from Paint; width 0.0 is a 1-device-pixel hairline (ADR-0098 §6).
        let effective_width = if paint.stroke_width <= 0.0 {
            1.0 / self.max_scale.max(f32::EPSILON)
        } else {
            paint.stroke_width as f32
        };
        let options = StrokeOptions::default()
            .with_tolerance(self.fill_tolerance())
            .with_line_width(effective_width)
            .with_line_cap(match paint.stroke_cap {
                StrokeCap::Butt => LineCap::Butt,
                StrokeCap::Round => LineCap::Round,
                StrokeCap::Square => LineCap::Square,
            })
            .with_line_join(match paint.stroke_join {
                StrokeJoin::Miter => LineJoin::Miter,
                StrokeJoin::Round => LineJoin::Round,
                StrokeJoin::Bevel => LineJoin::Bevel,
            })
            .with_miter_limit(4.0);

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

        Ok((&self.geometry.vertices, &self.geometry.indices))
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
        let mut path_builder = Path::builder();

        let center = rect.center();
        let rx = rect.width() / 2.0;
        let ry = rect.height() / 2.0;

        // Handle near-zero sweep: emit a degenerate path (just the start point)
        if sweep_angle.abs() < 1e-6 {
            let start_x = center.x + rx * f64::from(start_angle.cos());
            let start_y = center.y + ry * f64::from(start_angle.sin());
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
            center: lyon::geom::point(center.x as f32, center.y as f32),
            radii: lyon::geom::vector(rx as f32, ry as f32),
            start_angle: lyon::geom::Angle::radians(start_angle),
            sweep_angle: lyon::geom::Angle::radians(sweep_angle),
            x_rotation: lyon::geom::Angle::radians(0.0),
        };

        let arc_start = arc.from();

        if use_center {
            // Pie slice: start from center, line to arc start
            path_builder.begin(lyon::geom::point(center.x as f32, center.y as f32));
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
            path_builder.line_to(lyon::geom::point(center.x as f32, center.y as f32));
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

    /// Tessellate a double rounded rectangle (ring/border with inner cutout)
    ///
    /// Creates a path with two contours: outer (positive winding) and inner
    /// (negative winding). The result is a ring or border where the inner
    /// RRect is cut out from the outer RRect.
    ///
    /// # Arguments
    /// * `outer` - Outer rounded rectangle
    /// * `inner` - Inner rounded rectangle (cutout)
    /// * `paint` - Paint style (color)
    ///
    /// # Returns
    /// Tuple of (vertices, indices) ready for GPU upload
    #[expect(
        clippy::similar_names,
        reason = "tl_x/tl_y, tr_x/tr_y and the other corner pairs are the geometry's own names"
    )]
    pub(crate) fn tessellate_drrect(
        &mut self,
        outer: &RRect,
        inner: &RRect,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        let mut path_builder = Path::builder();

        // Helper to add an RRect to the path builder with specified winding
        let add_rrect = |builder: &mut lyon::path::path::Builder,
                         rrect: &RRect,
                         winding: lyon::path::Winding| {
            let rect = rrect.rect;
            let left = rect.left();
            let top = rect.top();
            let right = rect.right();
            let bottom = rect.bottom();

            // Get corner radii (clamp to half the smallest dimension)
            let max_radius_x = rect.width() / 2.0;
            let max_radius_y = rect.height() / 2.0;

            let tl_x = rrect.top_left.x.min(max_radius_x);
            let tl_y = rrect.top_left.y.min(max_radius_y);
            let tr_x = rrect.top_right.x.min(max_radius_x);
            let tr_y = rrect.top_right.y.min(max_radius_y);
            let br_x = rrect.bottom_right.x.min(max_radius_x);
            let br_y = rrect.bottom_right.y.min(max_radius_y);
            let bl_x = rrect.bottom_left.x.min(max_radius_x);
            let bl_y = rrect.bottom_left.y.min(max_radius_y);

            // Build the path based on winding direction
            match winding {
                lyon::path::Winding::Positive => {
                    // Clockwise: top-left -> top-right -> bottom-right -> bottom-left
                    builder.begin(lyon::geom::point((left + tl_x) as f32, top as f32));

                    // Top edge to top-right corner
                    builder.line_to(lyon::geom::point((right - tr_x) as f32, top as f32));
                    // Top-right corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(right as f32, top as f32),
                        lyon::geom::point(right as f32, (top + tr_y) as f32),
                    );

                    // Right edge to bottom-right corner
                    builder.line_to(lyon::geom::point(right as f32, (bottom - br_y) as f32));
                    // Bottom-right corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(right as f32, bottom as f32),
                        lyon::geom::point((right - br_x) as f32, bottom as f32),
                    );

                    // Bottom edge to bottom-left corner
                    builder.line_to(lyon::geom::point((left + bl_x) as f32, bottom as f32));
                    // Bottom-left corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(left as f32, bottom as f32),
                        lyon::geom::point(left as f32, (bottom - bl_y) as f32),
                    );

                    // Left edge to top-left corner
                    builder.line_to(lyon::geom::point(left as f32, (top + tl_y) as f32));
                    // Top-left corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(left as f32, top as f32),
                        lyon::geom::point((left + tl_x) as f32, top as f32),
                    );

                    builder.close();
                }
                lyon::path::Winding::Negative => {
                    // Counter-clockwise: top-left -> bottom-left -> bottom-right -> top-right
                    builder.begin(lyon::geom::point((left + tl_x) as f32, top as f32));

                    // Top-left corner (reverse)
                    builder.quadratic_bezier_to(
                        lyon::geom::point(left as f32, top as f32),
                        lyon::geom::point(left as f32, (top + tl_y) as f32),
                    );

                    // Left edge to bottom-left corner
                    builder.line_to(lyon::geom::point(left as f32, (bottom - bl_y) as f32));
                    // Bottom-left corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(left as f32, bottom as f32),
                        lyon::geom::point((left + bl_x) as f32, bottom as f32),
                    );

                    // Bottom edge to bottom-right corner
                    builder.line_to(lyon::geom::point((right - br_x) as f32, bottom as f32));
                    // Bottom-right corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(right as f32, bottom as f32),
                        lyon::geom::point(right as f32, (bottom - br_y) as f32),
                    );

                    // Right edge to top-right corner
                    builder.line_to(lyon::geom::point(right as f32, (top + tr_y) as f32));
                    // Top-right corner
                    builder.quadratic_bezier_to(
                        lyon::geom::point(right as f32, top as f32),
                        lyon::geom::point((right - tr_x) as f32, top as f32),
                    );

                    // Top edge back to start
                    builder.line_to(lyon::geom::point((left + tl_x) as f32, top as f32));

                    builder.close();
                }
            }
        };

        // Add outer RRect with positive winding (filled)
        add_rrect(&mut path_builder, outer, lyon::path::Winding::Positive);

        // Add inner RRect with negative winding (cutout)
        add_rrect(&mut path_builder, inner, lyon::path::Winding::Negative);

        let path = path_builder.build();
        // The cutout is built from opposite windings, so either fill rule rings
        // the inner region correctly; use NonZero to match the FLUI
        // default.
        self.tessellate_fill(&path, paint, FillRule::NonZero)
    }

    // ===== Additional methods for FramePainter =====

    /// Tessellate a rounded rectangle (RRect) with per-corner radii
    ///
    /// Builds a lyon path with independent corner arcs, supporting
    /// different radii for each corner of the rectangle.
    pub(crate) fn tessellate_rrect(
        &mut self,
        rrect: RRect,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        let mut path_builder = Path::builder();

        let rect = rrect.rect;
        let left = rect.left();
        let top = rect.top();
        let right = rect.right();
        let bottom = rect.bottom();

        // Clamp corner radii to half the smallest dimension
        let max_radius_x = rect.width() / 2.0;
        let max_radius_y = rect.height() / 2.0;

        let tl_x = rrect.top_left.x.min(max_radius_x);
        let tl_y = rrect.top_left.y.min(max_radius_y);
        let tr_x = rrect.top_right.x.min(max_radius_x);
        let tr_y = rrect.top_right.y.min(max_radius_y);
        let br_x = rrect.bottom_right.x.min(max_radius_x);
        let br_y = rrect.bottom_right.y.min(max_radius_y);
        let bl_x = rrect.bottom_left.x.min(max_radius_x);
        let bl_y = rrect.bottom_left.y.min(max_radius_y);

        // Start at top-left, after the corner arc
        path_builder.begin(lyon::geom::point((left + tl_x) as f32, top as f32));

        // Top edge to top-right corner
        path_builder.line_to(lyon::geom::point((right - tr_x) as f32, top as f32));
        // Top-right corner
        path_builder.quadratic_bezier_to(
            lyon::geom::point(right as f32, top as f32),
            lyon::geom::point(right as f32, (top + tr_y) as f32),
        );

        // Right edge to bottom-right corner
        path_builder.line_to(lyon::geom::point(right as f32, (bottom - br_y) as f32));
        // Bottom-right corner
        path_builder.quadratic_bezier_to(
            lyon::geom::point(right as f32, bottom as f32),
            lyon::geom::point((right - br_x) as f32, bottom as f32),
        );

        // Bottom edge to bottom-left corner
        path_builder.line_to(lyon::geom::point((left + bl_x) as f32, bottom as f32));
        // Bottom-left corner
        path_builder.quadratic_bezier_to(
            lyon::geom::point(left as f32, bottom as f32),
            lyon::geom::point(left as f32, (bottom - bl_y) as f32),
        );

        // Left edge to top-left corner
        path_builder.line_to(lyon::geom::point(left as f32, (top + tl_y) as f32));
        // Top-left corner
        path_builder.quadratic_bezier_to(
            lyon::geom::point(left as f32, top as f32),
            lyon::geom::point((left + tl_x) as f32, top as f32),
        );

        path_builder.close();

        let path = path_builder.build();
        // Convex rounded rect: fill rule is moot; pass the FLUI default.
        self.dispatch_on_style(&path, paint)
    }

    /// Tessellate a stroked rectangle without allocating an intermediate `lyon::Path`.
    pub(crate) fn tessellate_rect_stroke(
        &mut self,
        rect: Rect<f64>,
        paint: &Paint,
    ) -> Result<(&[Vertex], &[u32])> {
        use lyon::path::PathEvent;

        let p0 = lyon::geom::point(rect.left() as f32, rect.top() as f32);
        let p1 = lyon::geom::point(rect.right() as f32, rect.top() as f32);
        let p2 = lyon::geom::point(rect.right() as f32, rect.bottom() as f32);
        let p3 = lyon::geom::point(rect.left() as f32, rect.bottom() as f32);
        let events = [
            PathEvent::Begin { at: p0 },
            PathEvent::Line { from: p0, to: p1 },
            PathEvent::Line { from: p1, to: p2 },
            PathEvent::Line { from: p2, to: p3 },
            PathEvent::End {
                last: p3,
                first: p0,
                close: true,
            },
        ];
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
        use lyon::path::PathEvent;
        use lyon::path::iterator::PathIterator;
        use lyon::tessellation::{LineCap, LineJoin};

        if !dash_pattern.is_valid() {
            return self.tessellate_stroke_events(make_events(), paint);
        }

        let intervals = &dash_pattern.intervals;
        self.scratch_dash_intervals.clear();
        if intervals.len().is_multiple_of(2) {
            self.scratch_dash_intervals
                .extend(intervals.iter().map(|&v| v as f32));
        } else {
            self.scratch_dash_intervals
                .extend(intervals.iter().chain(intervals.iter()).map(|&v| v as f32));
        }

        let cycle_length: f32 = self.scratch_dash_intervals.iter().sum();
        if cycle_length <= 0.0 {
            return self.tessellate_stroke_events(make_events(), paint);
        }

        let events = make_events();
        self.scratch_dash_paths.clear();
        let mut phase = dash_pattern.phase as f32 % cycle_length;
        if phase < 0.0 {
            phase += cycle_length;
        }

        let interval_len = self.scratch_dash_intervals.len();
        let mut interval_idx = 0usize;
        let mut remaining_in_interval = self.scratch_dash_intervals[0];
        let mut consumed = 0.0f32;
        while consumed + remaining_in_interval <= phase && interval_idx < interval_len {
            consumed += remaining_in_interval;
            interval_idx = (interval_idx + 1) % interval_len;
            remaining_in_interval = self.scratch_dash_intervals[interval_idx];
        }
        remaining_in_interval -= phase - consumed;
        let is_drawing = interval_idx.is_multiple_of(2);

        let mut drawing = is_drawing;
        let mut remaining = remaining_in_interval;

        let mut current_builder = drawing.then(|| Path::builder_with_attributes(0));
        let mut started_subpath = false;
        let mut contour_start = 0;
        let mut starts_on_dash = false;
        let mut ends_on_dash = false;
        let dash_tol = self.dash_tolerance();

        for event in events.flattened(dash_tol) {
            let (from, to, closed) = match event {
                PathEvent::Begin { .. } => {
                    contour_start = self.scratch_dash_paths.len();
                    starts_on_dash = drawing;
                    ends_on_dash = false;
                    current_builder = drawing.then(|| Path::builder_with_attributes(0));
                    continue;
                }
                PathEvent::Line { from, to } => (from, to, false),
                PathEvent::End {
                    last,
                    first,
                    close: true,
                } => (last, first, true),
                PathEvent::End { close: false, .. } => {
                    finish_dashed_contour(
                        &mut self.scratch_dash_paths,
                        &mut current_builder,
                        &mut started_subpath,
                        contour_start,
                        false,
                    );
                    if self.scratch_dash_paths.len() > MAX_DASH_SEGMENTS {
                        self.scratch_dash_paths.clear();
                        return self.tessellate_stroke_events(make_events(), paint);
                    }
                    continue;
                }
                PathEvent::Quadratic { .. } | PathEvent::Cubic { .. } => continue,
            };
            let dx = to.x - from.x;
            let dy = to.y - from.y;
            let seg_length = dx.hypot(dy);
            if !seg_length.is_finite() {
                return Err(TessellationError::StrokeFailed(
                    "dashed contour has non-finite segment length".to_owned(),
                ));
            }
            if seg_length >= f32::EPSILON {
                let dir_x = dx / seg_length;
                let dir_y = dy / seg_length;

                let mut offset = 0.0f32;

                while offset < seg_length {
                    let available = seg_length - offset;
                    let consume = remaining.min(available);
                    let next_offset = offset + consume;
                    if !next_offset.is_finite() || next_offset <= offset {
                        return Err(TessellationError::StrokeFailed(
                            "dashed interval does not advance at raster precision".to_owned(),
                        ));
                    }

                    let start_x = from.x + dir_x * offset;
                    let start_y = from.y + dir_y * offset;
                    let end_x = from.x + dir_x * next_offset;
                    let end_y = from.y + dir_y * next_offset;

                    ends_on_dash = drawing;
                    if drawing && let Some(ref mut builder) = current_builder {
                        if !started_subpath {
                            builder.begin(lyon::geom::point(start_x, start_y), &[]);
                            started_subpath = true;
                        }
                        builder.line_to(lyon::geom::point(end_x, end_y), &[]);
                    }

                    remaining -= consume;
                    offset = next_offset;

                    if remaining <= f32::EPSILON {
                        if drawing && started_subpath {
                            if self.scratch_dash_paths.len() >= MAX_DASH_SEGMENTS {
                                self.scratch_dash_paths.clear();
                                return self.tessellate_stroke_events(make_events(), paint);
                            }
                            if let Some(mut builder) = current_builder.take() {
                                builder.end(false);
                                self.scratch_dash_paths.push(builder.build());
                            }
                            started_subpath = false;
                        }
                        interval_idx = (interval_idx + 1) % interval_len;
                        drawing = interval_idx.is_multiple_of(2);
                        remaining = self.scratch_dash_intervals[interval_idx];
                        if drawing {
                            current_builder = Some(Path::builder_with_attributes(0));
                        } else {
                            current_builder = None;
                        }
                    }
                }
            }
            if closed {
                finish_dashed_contour(
                    &mut self.scratch_dash_paths,
                    &mut current_builder,
                    &mut started_subpath,
                    contour_start,
                    starts_on_dash && ends_on_dash,
                );
                if self.scratch_dash_paths.len() > MAX_DASH_SEGMENTS {
                    self.scratch_dash_paths.clear();
                    return self.tessellate_stroke_events(make_events(), paint);
                }
            }
        }

        let effective_width = if paint.stroke_width <= 0.0 {
            1.0 / self.max_scale.max(f32::EPSILON)
        } else {
            paint.stroke_width as f32
        };
        let options = StrokeOptions::default()
            .with_tolerance(self.fill_tolerance())
            .with_line_width(effective_width)
            .with_line_cap(match paint.stroke_cap {
                StrokeCap::Butt => LineCap::Butt,
                StrokeCap::Round => LineCap::Round,
                StrokeCap::Square => LineCap::Square,
            })
            .with_line_join(match paint.stroke_join {
                StrokeJoin::Miter => LineJoin::Miter,
                StrokeJoin::Round => LineJoin::Round,
                StrokeJoin::Bevel => LineJoin::Bevel,
            })
            .with_miter_limit(4.0);

        self.geometry.vertices.clear();
        self.geometry.indices.clear();

        for dash_path in &self.scratch_dash_paths {
            self.stroke_tessellator
                .tessellate_path(
                    dash_path,
                    &options,
                    &mut BuffersBuilder::new(
                        &mut self.geometry,
                        StrokeVertexConstructor { color: paint.color },
                    ),
                )
                .map_err(|e| TessellationError::StrokeFailed(e.to_string()))?;
        }

        Ok((&self.geometry.vertices, &self.geometry.indices))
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
            tessellator.scratch_dash_paths.capacity() <= MAX_DASH_SEGMENTS * 2,
            "scratch_dash_paths grew past MAX_DASH_SEGMENTS: {}",
            tessellator.scratch_dash_paths.capacity()
        );
    }
}
