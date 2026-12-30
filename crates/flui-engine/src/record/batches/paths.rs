//! Paths: tiles of a contour or an outline, and triangles where the tiles refuse one.

use crate::{
    device::samples::SingleCoverage,
    resources::{generation::Generation, recency::EntryId},
    shaders::keys::PipelineKey,
};
use flui_foundation::geometry::{Point, Rect};
use flui_painting::paint::{BlendMode, Paint, PaintStyle};
use flui_painting::{paint::Path, paint::Shader, styling::Color};

use super::{
    super::{
        command_ir::{
            AdvancedShapeOp, DrawItem, DrawSegment, PathFill, PathGeometry, ResidentMeshBatch,
            ResidentMeshDraw, TilePlacement,
        },
        path_cache::{SolidPathHit, TileHit},
        path_tiles::{MAX_HALF_BOX, TileScale},
        state_stack::GpuStateStack,
        vertex::Vertex,
    },
    DrawBatcher, RecordTarget, ShaderGeometry,
    gradients::{HeaderRamp, MAX_GRADIENT_STOPS, packed_geometry, place_header},
};

/// What the tiles of a path are filled with.
#[derive(Clone, Copy)]
enum TileInk<'a> {
    Color(Color),
    /// A linear, radial or sweep gradient.
    Gradient(&'a Shader),
}

impl<'a> TileInk<'a> {
    /// What `paint` fills tiles with; `None` for an image or a fragment program, which draw
    /// through pipelines of their own, and for a gradient under another mode than `SrcOver`:
    /// the warm-up would build six pipelines more a mode for a draw next to none make.
    fn of(paint: &'a Paint) -> Option<Self> {
        match &paint.shader {
            // A solid shader supplies its whole colour, its alpha included.
            Some(Shader::Solid { color }) => Some(Self::Color(*color)),
            Some(
                shader @ (Shader::LinearGradient { .. }
                | Shader::RadialGradient { .. }
                | Shader::SweepGradient { .. }),
            ) => (paint.blend_mode == BlendMode::SrcOver).then_some(Self::Gradient(shader)),
            _ => (!DrawBatcher::shades_with_gradient_pipeline(paint))
                .then_some(Self::Color(paint.color)),
        }
    }
}

/// Where the tiles of a path are drawn.
#[derive(Clone, Copy)]
enum TilesOnto {
    /// In the pass of its neighbours, with this key, which blends whatever the paint's alpha,
    /// since the coverage is in the colour.
    Segment(PipelineKey),
    /// Onto nothing, before that is mixed with a copy of what is under it by this mode, which the
    /// device does not draw in place.
    Scratch(BlendMode),
}

impl TilesOnto {
    /// `None` for a mode the device draws in place by states that need the coverage apart.
    fn of(paint: &Paint, target: &RecordTarget<'_>) -> Option<Self> {
        let mode = paint.blend_mode;
        match PipelineKey::for_tiles(mode, target.blends) {
            Some(key) => Some(Self::Segment(key)),
            None => (!target.blends.draws_in_place(mode)).then_some(Self::Scratch(mode)),
        }
    }
}

/// What one instance of an entry the path cache keeps on the device draws.
struct ResidentShape {
    slot: EntryId,
    generation: Generation,
    geometry: PathGeometry,
    fill: PathFill,
    /// The entry's box in its own space, `[left, top, right, bottom]`.
    bounds: [f32; 4],
    pipeline_key: PipelineKey,
    single_coverage: SingleCoverage,
}

impl ResidentShape {
    /// Records the instance `draw` of the entry, under the scissor and the clip in force.
    fn push(self, segment: &mut DrawSegment, state: &GpuStateStack, draw: ResidentMeshDraw) {
        let Ok(instance_start) = u32::try_from(segment.resident_mesh_instances.len()) else {
            return;
        };
        segment
            .resident_mesh_instances
            .push(&mut segment.budget, draw);
        segment.push_resident_mesh_batch(
            ResidentMeshBatch {
                slot: self.slot,
                generation: self.generation,
                geometry: self.geometry,
                fill: self.fill,
                mesh_bounds: self.bounds,
                pipeline_key: self.pipeline_key,
                scissor: state.current_scissor(),
                clip: state.active_clip(),
                instance_start,
                instance_count: 1,
                single_coverage: self.single_coverage,
            },
            state.clip_chain_ref(),
            None,
        );
    }
}

/// Where a path drawn as tiles lies in a gradient.
struct GradientPlace {
    /// The index of the gradient's header among the segment's stops.
    header: u32,
    /// The origin of tile space in the box of the gradient.
    origin: [f32; 2],
}

/// Adds the stops of `shader`, a gradient, and its header to the open segment for the path of
/// `tiles`, or to the next one where they do not fit in this. `None`, and nothing is recorded,
/// for a gradient [`DrawBatcher::dispatch_shader`] refuses or cannot place, which says why.
fn place_in_gradient(
    target: &mut RecordTarget<'_>,
    shader: &Shader,
    opacity: f32,
    tiles: &TileHit,
    scale: TileScale,
    linear: [f32; 4],
) -> Option<GradientPlace> {
    let colors = shader.ramp()?.stops().len();
    if colors == 0 || colors > MAX_GRADIENT_STOPS {
        return None;
    }
    // The gradient is laid over the box the tiles colour a pixel in: ink on the half pixel
    // around the path takes the gradient's own colour there.
    let grown = f64::from(MAX_HALF_BOX * scale.drawn_lean().reach());
    let [left, top, right, bottom] = tiles.contour;
    let [left, top, right, bottom] =
        [left - grown, top - grown, right + grown, bottom + grown].map(|edge| edge / scale.units());
    let [across, down] = tiles.anchor;
    let bounds = Rect::from_ltrb(across + left, down + top, across + right, down + bottom);
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let packed = packed_geometry(shader, bounds).ok()??;
    let [m00, m01, m10, m11] = linear.map(f64::from);
    let pixels = bounds.width() * bounds.height() * (m00 * m11 - m01 * m10).abs();
    let budget = &target.segment.budget;
    let ramp = target.ramps.pack(shader, opacity, pixels, budget)?;
    let box_size = [bounds.width() as f32, bounds.height() as f32];
    let to_box = scale.units().recip() as f32;
    let place = |target: &mut RecordTarget<'_>| {
        let ramp = HeaderRamp::New(&ramp);
        place_header(target.segment, &ramp, &packed, box_size, to_box)
    };
    let placed = place(target).or_else(|| {
        target.seal();
        place(target)
    })?;
    Some(GradientPlace {
        header: placed.header,
        origin: [-left as f32, -top as f32],
    })
}

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
impl DrawBatcher {
    /// Record a filled or stroked path as tiles of its contour or its outline, whatever shades
    /// it, and one the tiles do not draw from the per-frame tessellation cache.
    ///
    /// # Branch ordering (must be preserved for byte-identical output)
    ///
    /// 1. Prime the tessellator flatten-tolerance from the current CTM scale.
    /// 2. A path with a mask filter is its blurred coverage (`draw_mask_blurred_path`).
    /// 3. A path whose paint does not share smooth edges is a fill over its tiles
    ///    (`draw_on_tiles`). What the tiles refuse goes on.
    /// 4. Triangles in a gradient, an image or a program are shaded where they land
    ///    (`draw_shaded_path`).
    /// 5. Triangles in a colour come from the cache, or are tessellated into it
    ///    (`draw_coloured_mesh`).
    pub(crate) fn draw_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        // Snapshot world scale once: it drives flatten-tolerance in the tessellator
        // AND the cache-key bucket, so a single read guarantees they can never desync
        // (scale-1 geometry must not be reused at scale 8, which would facet).
        let max_scale = state.max_scale();
        self.tessellator.set_max_scale(max_scale);

        if let Some(filter) = paint.mask_filter {
            self.draw_mask_blurred_path(target, state, path, paint, filter);
            return;
        }

        let hairline = (paint.style == PaintStyle::Stroke && paint.stroke_width <= 0.0)
            .then(|| within_miter_limit(paint, 0.0));
        let paint = hairline.as_deref().unwrap_or(paint);

        // The pixels of a stroke without anti-aliasing are whole, so one thinner than a pixel would
        // miss some: it is a hairline of a fainter colour whatever draws it (ADR-0454 §5).
        let whole_pixels = (!paint.anti_alias).then(|| effective_stroke_paint(paint, state));
        let paint = whole_pixels.as_deref().unwrap_or(paint);
        if self.draw_on_tiles(target, state, path, paint) {
            return;
        }

        // A tessellated stroke thinner than a pixel draws at the hairline's
        // width with its alpha scaled, or at its true width (ADR-0454 §5).
        let hairline = paint
            .anti_alias
            .then(|| effective_stroke_paint(paint, state));
        let paint = hairline.as_deref().unwrap_or(paint);
        if Self::shades_with_gradient_pipeline(paint) {
            self.draw_shaded_path(target, state, path, paint, max_scale);
        } else {
            self.draw_coloured_mesh(target, state, path, paint, max_scale);
        }
    }

    /// Records `path` as a fill over its tiles, a stroke over the tiles of its outline
    /// (ADR-0520). `false` where it is drawn from triangles, and nothing was recorded.
    ///
    /// Whole pixels leave no seam between two paths that meet, so a path without
    /// anti-aliasing is tiles where a smooth one that asks for edges without seams
    /// (`Paint::shares_edges`) is triangles.
    fn draw_on_tiles(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
    ) -> bool {
        if paint.anti_alias && paint.shares_edges {
            return false;
        }
        // A colour or a gradient is an instance of the tiles, under a blend mode its coverage
        // folds into (ADR-0512), and a colour under a mode that is mixed with a copy of what is
        // under it too, since the copy is mixed with the shape as `SrcOver` drew it.
        if let Some(ink) = TileInk::of(paint)
            && let Some(onto) = TilesOnto::of(paint, target)
            && self.draw_as_tiles(target, state, path, paint, ink, onto)
        {
            return true;
        }
        // An image or a program is a fill whose shader reads the tiles (ADR-0555): under any
        // blend mode, since what cannot fold a coverage keeps it beside the colour.
        self.shade_tiles(target, state, path, paint)
    }

    /// Records the triangles of a path in one colour and that no tiles draw: from the cache,
    /// whose positions are local to the path, or tessellated into it.
    ///
    /// The key is the path's geometry, the paint's tessellation parameters and dash pattern,
    /// and the bucketed world scale, so a scale-1 entry is not reused at a larger scale with
    /// scale-1 chord density.
    fn draw_coloured_mesh(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        max_scale: f32,
    ) {
        let key = self.path_cache.key(path, paint, max_scale);
        let pipeline_key = PipelineKey::from_paint(paint);
        let single_coverage = Self::classify_tessellated_coverage(paint, state, target.blends);

        // A mode the device does not draw in place diverts to `DrawItem::AdvancedShape` and
        // stays baked (ADR-0466).
        let hit = if target.blends.draws_in_place(pipeline_key.blend_mode()) {
            self.path_cache.get_for_solid(&key)
        } else {
            (self.path_cache.get(&key))
                .map(|(positions, indices)| SolidPathHit::Baked(positions, indices))
        };
        match hit {
            Some(SolidPathHit::Resident {
                slot,
                generation,
                bounds,
            }) => {
                let transform = state.current_transform();
                let affine = [
                    transform.x_axis.x,
                    transform.x_axis.y,
                    transform.y_axis.x,
                    transform.y_axis.y,
                    transform.w_axis.x,
                    transform.w_axis.y,
                ];
                if !affine.iter().all(|v| v.is_finite()) {
                    return;
                }
                let color = paint.color.to_rgba_f32_array();
                let shape = ResidentShape {
                    slot,
                    generation,
                    geometry: PathGeometry::Mesh,
                    fill: PathFill::Color,
                    bounds,
                    pipeline_key,
                    single_coverage,
                };
                shape.push(target.segment, state, ResidentMeshDraw { affine, color });
            }
            Some(SolidPathHit::Baked(positions, indices)) => {
                // `shape.wgsl` has no model matrix: the submit bakes the current transform
                // into the cached local positions, in the paint's present colour.
                let rgba = paint.color.to_rgba_f32_array();
                let vertices = (positions.iter()).map(|&pos| Vertex::new(pos, rgba, [0.0, 0.0]));
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices,
                    indices,
                    pipeline_key,
                    single_coverage,
                );
            }
            None => {
                let Some((vertices, indices)) =
                    tessellate_outline(&mut self.tessellator, target.segment, path, paint)
                else {
                    return;
                };
                self.scratch_positions.clear();
                self.scratch_positions
                    .extend(vertices.iter().map(|v| v.position));
                self.path_cache
                    .insert(&key, &self.scratch_positions, indices);
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices.iter().copied(),
                    indices,
                    pipeline_key,
                    single_coverage,
                );
            }
        }
    }

    /// Records `path`, a fill or a stroke, as tiles (ADR-0512): one instance of the tiles
    /// the path cache keeps for the scale of the current transform, in `ink`, drawn
    /// `onto` the open segment or a scratch. `false` where the path is not drawn as
    /// tiles, and nothing was recorded.
    fn draw_as_tiles(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        ink: TileInk<'_>,
        onto: TilesOnto,
    ) -> bool {
        let transform = state.current_transform();
        let linear = [
            transform.x_axis.x,
            transform.x_axis.y,
            transform.y_axis.x,
            transform.y_axis.y,
        ];
        let Some(scale) = TileScale::of(linear.map(f64::from)) else {
            return false;
        };
        let Some(tiles) = self.path_cache.tiles(path, paint, scale, state.max_scale()) else {
            return false;
        };
        // The instance takes tile space to device pixels: the path's
        // transform over the tile units to a unit of the path, from where
        // the transform puts the path's anchor.
        let scale = tiles.scale;
        let [m00, m01, m10, m11] = scale.to_device(linear.map(f64::from)).map(|m| m as f32);
        let [across, down] = tiles.anchor;
        let placed = |x: f32, y: f32, w: f32| {
            (f64::from(x) * across + f64::from(y) * down + f64::from(w)) as f32
        };
        let affine = [
            m00,
            m01,
            m10,
            m11,
            placed(transform.x_axis.x, transform.y_axis.x, transform.w_axis.x),
            placed(transform.x_axis.y, transform.y_axis.y, transform.w_axis.y),
        ];
        let is_finite = affine.iter().all(|v| v.is_finite());
        let (draw, fill) = match ink {
            _ if !is_finite => return matches!(ink, TileInk::Color(_)),
            TileInk::Color(color) => {
                let color = color.to_rgba_f32_array();
                (ResidentMeshDraw { affine, color }, PathFill::Color)
            }
            TileInk::Gradient(shader) => {
                let opacity = paint.color.alpha_f32();
                let Some(place) = place_in_gradient(target, shader, opacity, &tiles, scale, linear)
                else {
                    return false;
                };
                let draw = ResidentMeshDraw::in_gradient(
                    affine,
                    place.header,
                    place.origin,
                    scale.drawn_lean(),
                );
                (draw, PathFill::Gradient)
            }
        };
        let shape = ResidentShape {
            slot: tiles.slot,
            generation: tiles.generation,
            geometry: if paint.anti_alias {
                PathGeometry::Tiles
            } else {
                PathGeometry::HardTiles
            },
            fill,
            bounds: tiles.bounds,
            pipeline_key: match onto {
                TilesOnto::Segment(key) => key,
                TilesOnto::Scratch(_) => PipelineKey::alpha_blend(),
            },
            single_coverage: SingleCoverage::NotNeeded,
        };
        match onto {
            TilesOnto::Segment(_) => shape.push(target.segment, state, draw),
            TilesOnto::Scratch(mode) => {
                let place = TilePlacement {
                    linear: [m00, m01, m10, m11].map(f64::from),
                    origin: [affine[4], affine[5]].map(f64::from),
                };
                let device_bounds = place.bounds_of(tiles.bounds.map(f64::from));
                // What precedes the shape is drawn before the pixels under it are copied.
                target.seal();
                let (apart, is_recorded) = target.segment.record_sibling(|segment| {
                    shape.push(segment, state, draw);
                    true
                });
                if is_recorded {
                    target.push_apart(DrawItem::AdvancedShape(AdvancedShapeOp {
                        segment: apart.seal(),
                        mode,
                        device_bounds,
                        stage: None,
                    }));
                }
            }
        }
        true
    }

    /// Record the triangles of a path whose paint carries a shader and that no tiles draw.
    ///
    /// The tessellated outline (a fill, a stroke or a dashed stroke, in local space) is the
    /// coverage; the shader is evaluated where it lands, under the current transform, clip and
    /// blend mode, as it is for a rounded box. In a gradient the outline draws in a four-sample
    /// pass, like the solid tessellated route (ADR-0454 §2); in an image or a program at one
    /// sample, in whole pixels (ADR-0555 §1).
    ///
    /// Outlines share the solid route's path cache: an entry is local
    /// geometry, independent of how it is painted.
    fn draw_shaded_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        max_scale: f32,
    ) {
        let key = self.path_cache.key(path, paint, max_scale);
        if let Some((positions, indices)) = self.path_cache.get(&key) {
            Self::draw_shaded_mesh(target, state, positions, indices, paint);
            return;
        }
        let Some((vertices, indices)) =
            tessellate_outline(&mut self.tessellator, target.segment, path, paint)
        else {
            return;
        };
        self.scratch_positions.clear();
        self.scratch_positions
            .extend(vertices.iter().map(|v| v.position));
        Self::draw_shaded_mesh(target, state, &self.scratch_positions, indices, paint);
        self.path_cache
            .insert(&key, &self.scratch_positions, indices);
    }

    /// Paint local-space triangles with the shader of `paint`; the
    /// triangles are the coverage.
    fn draw_shaded_mesh(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        positions: &[[f32; 2]],
        indices: &[u32],
        paint: &Paint,
    ) {
        let handled = Self::dispatch_shader(
            target,
            state,
            positions_bounds(positions),
            paint,
            ShaderGeometry::Mesh { positions, indices },
        );
        debug_assert!(
            handled,
            "BUG: dispatch_shader declined a shader shades_with_gradient_pipeline admitted"
        );
    }
}

/// The local-space bounding box of tessellated positions; empty at the origin
/// for no positions.
fn positions_bounds(positions: &[[f32; 2]]) -> Rect<f64> {
    let Some(&[x, y]) = positions.first() else {
        return Rect::ZERO;
    };
    let start = [f64::from(x), f64::from(y), f64::from(x), f64::from(y)];
    let [left, top, right, bottom] = positions.iter().fold(start, |[l, t, r, b], &[x, y]| {
        let (x, y) = (f64::from(x), f64::from(y));
        [l.min(x), t.min(y), r.max(x), b.max(y)]
    });
    Rect::from_ltrb(left, top, right, bottom)
}

/// The miter limit up to which a corner of a stroke a pixel wide stays within a pixel of its
/// path, the one the damage of a list adds to its extent (`DamageRect::AA_MARGIN`).
const SHORT_MITER: f64 = 2.0;

/// `paint` of a stroke `width` pixels wide that is drawn a pixel wide, with its corners cut to no more
/// than a pixel past what they would reach at its own width, which is what the extent of a display
/// list tells.
fn within_miter_limit(paint: &Paint, width: f64) -> std::borrow::Cow<'_, Paint> {
    let most = SHORT_MITER + paint.stroke_miter_limit * width;
    if paint.stroke_miter_limit.is_finite() && paint.stroke_miter_limit > most {
        std::borrow::Cow::Owned(paint.clone().with_stroke_miter_limit(most))
    } else {
        std::borrow::Cow::Borrowed(paint)
    }
}

/// The paint a tessellated stroke thinner than a pixel draws with
/// (ADR-0454 §5), after Skia's `DrawTreatAAStrokeAsHairline`.
///
/// Its device lengths are `len0 = |M (w, 0)|` and `len1 = |M (0, w)|` for its
/// width `w` and the linear part `M` of the current transform. In an
/// `Absorbing`, `Saturating` or `Advanced` mode a stroke with both lengths at
/// most one pixel is tessellated at the hairline's local width,
/// `1 / max_scale`, and its alpha is multiplied by `(len0 + len1) / 2`. A
/// stroke with either length above one pixel, and every stroke in a
/// `Replacing` or `Masking` mode, keeps its true width: a scaled alpha would
/// replace the destination with a fainter colour, and the pass's samples give
/// its coverage. A width-0 hairline is left as it is.
pub(super) fn effective_stroke_paint<'a>(
    paint: &'a Paint,
    state: &GpuStateStack,
) -> std::borrow::Cow<'a, Paint> {
    if paint.style == PaintStyle::Fill
        || !(paint.stroke_width > 0.0 && paint.stroke_width.is_finite())
    {
        return std::borrow::Cow::Borrowed(paint);
    }
    match paint.blend_mode.coverage_class() {
        flui_painting::paint::CoverageClass::Absorbing
        | flui_painting::paint::CoverageClass::Saturating
        | flui_painting::paint::CoverageClass::Advanced => {}
        flui_painting::paint::CoverageClass::Replacing
        | flui_painting::paint::CoverageClass::Masking => {
            return std::borrow::Cow::Borrowed(paint);
        }
    }
    let m = state.current_transform();
    let len0 = paint.stroke_width * f64::from(m.x_axis.x.hypot(m.x_axis.y));
    let len1 = paint.stroke_width * f64::from(m.y_axis.x.hypot(m.y_axis.y));
    let max_scale = f64::from(crate::record::tessellator::clamp_tessellation_scale(
        state.max_scale(),
    ));
    if !(len0.is_finite() && len1.is_finite()) || len0 > 1.0 || len1 > 1.0 {
        return std::borrow::Cow::Borrowed(paint);
    }
    let coverage = len0.midpoint(len1);
    let mut adjusted = within_miter_limit(paint, coverage).into_owned();
    adjusted.stroke_width = 1.0 / max_scale;
    adjusted.color = paint
        .color
        .with_opacity((f64::from(paint.color.opacity()) * coverage).clamp(0.0, 1.0));
    // A gradient, an image shader and a fragment program read the paint's
    // alpha, so the coverage reaches them through it.
    std::borrow::Cow::Owned(adjusted)
}

/// Tessellates `path`'s outline under `paint`, a fill, a stroke or a dashed
/// stroke, once the path is admitted; `None` when it is refused or lyon fails.
///
/// A path is refused before lyon reads it:
/// - with a coordinate past `f32`, as [`GeometryError::Unrepresentable`]: a
///   finite value too large for the engine's payload is the engine's refusal
///   at its narrowing (ADR-0306 §4), which would otherwise make it infinite;
/// - with more commands than the frame's element budget has left, as a
///   [`RecordError::Limit`]: each command adds a vertex or more, so such a
///   path cannot fit, and lyon's work on it is bounded by the budget.
///
/// [`GeometryError::Unrepresentable`]: crate::error::GeometryError::Unrepresentable
/// [`RecordError::Limit`]: crate::record::command_ir::RecordError::Limit
pub(super) fn tessellate_outline<'t>(
    tessellator: &'t mut crate::record::tessellator::Tessellator,
    segment: &mut DrawSegment,
    path: &Path,
    paint: &Paint,
) -> Option<(&'t [Vertex], &'t [u32])> {
    use flui_painting::paint::PathCommand;

    let commands = path.commands();
    if !segment
        .budget
        .admits_elements("tessellated path commands", commands.len())
    {
        return None;
    }
    let check_point = |point: Point<f64>| -> Result<(), crate::error::GeometryError> {
        if !point.x.is_finite() || !point.y.is_finite() {
            Err(crate::error::GeometryError::NonFinite {
                context: "path coordinate",
            })
        } else if point.x.abs() > f64::from(f32::MAX) || point.y.abs() > f64::from(f32::MAX) {
            Err(crate::error::GeometryError::Unrepresentable {
                context: "path coordinate past f32",
            })
        } else {
            Ok(())
        }
    };
    let checked = commands.into_iter().try_for_each(|command| match command {
        PathCommand::MoveTo(point) | PathCommand::LineTo(point) => check_point(point),
        PathCommand::QuadraticTo(control, to) => {
            check_point(control).and_then(|()| check_point(to))
        }
        PathCommand::CubicTo(first, second, to) => check_point(first)
            .and_then(|()| check_point(second))
            .and_then(|()| check_point(to)),
        PathCommand::Close => Ok(()),
    });
    if let Err(error) = checked {
        segment
            .budget
            .record_error(crate::record::command_ir::RecordError::Geometry(error));
        return None;
    }
    let result = match (&paint.dash_pattern, paint.style) {
        (_, PaintStyle::Fill) => tessellator.tessellate_flui_path_fill(path, paint),
        (Some(dash), _) => tessellator.tessellate_flui_path_dashed_stroke(path, paint, dash),
        (None, _) => tessellator.tessellate_flui_path_stroke(path, paint),
    };
    result
        .inspect_err(|error| tracing::warn!(%error, "failed to tessellate a path"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::super::SegmentPool;
    use super::*;
    use flui_foundation::geometry::Offset;

    #[test]
    fn draw_line_rejects_non_finite_inputs_even_on_tessellation_path() {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        // BlendMode::Plus bypasses `try_draw_sdf_line` and goes to `draw_path`,
        // sealing any emitted batch into `draw_order`.
        let mut paint = Paint::stroke(Color::BLUE, 2.0);
        paint.blend_mode = BlendMode::Plus;

        batcher.draw_line(
            &mut target,
            &state,
            Point::new(f64::NAN, 0.0),
            Point::new(10.0, 10.0),
            &paint,
        );
        batcher.draw_line(
            &mut target,
            &state,
            Point::new(0.0, 0.0),
            Point::new(f64::INFINITY, 10.0),
            &paint,
        );
        let mut bad_width = paint;
        bad_width.stroke_width = f64::NAN;
        batcher.draw_line(
            &mut target,
            &state,
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
            &bad_width,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "non-finite line endpoints or stroke_width must emit no geometry"
        );
    }

    /// Records `path` under a uniform `scale` and tells whether a mesh reached the segment
    /// or a shape mixed with a copy of what is under it.
    fn records_a_mesh(path: &Path, paint: &Paint, scale: f32) -> bool {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let mut state = GpuStateStack::new();
        state.scale(scale, scale);
        batcher.draw_path(&mut target, &state, path, paint);
        !target.segment.vertices.is_empty()
            || target
                .order
                .iter()
                .any(|item| matches!(item, crate::record::command_ir::DrawItem::AdvancedShape(_)))
    }

    /// The tessellator keeps a mesh finite in local space, and a transform can still carry a
    /// vertex past the `f32` range: such a mesh draws nothing rather than reach the GPU, on the
    /// route that draws in place and on the one that mixes with a copy.
    #[test]
    fn a_mesh_the_transform_carries_past_f32_draws_nothing() {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(3.0e38, 0.0));
        path.line_to(Point::new(20.0, 20.0));
        path.close();
        for blend_mode in [BlendMode::SrcOver, BlendMode::Darken] {
            let mut paint = Paint::fill(Color::RED);
            paint.blend_mode = blend_mode;
            assert!(
                records_a_mesh(&path, &paint, 1.0),
                "{blend_mode:?}: a path reaching 3e38 draws at scale 1"
            );
            assert!(
                !records_a_mesh(&path, &paint, 2.0),
                "{blend_mode:?}: a scale of 2 carries 3e38 past f32, and the mesh draws nothing"
            );
        }
    }

    /// Records `path` with `paint` on a fresh segment of `budget` under
    /// `state`, and returns the segment's recording error with the calls into
    /// lyon it took.
    fn record_path(
        path: &Path,
        paint: &Paint,
        budget: crate::record::budget::RecordingBudget,
        state: &GpuStateStack,
    ) -> (Option<crate::record::command_ir::RecordError>, u64) {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        segment.budget = budget;
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        batcher.draw_path(&mut target, state, path, paint);
        (
            target.segment.budget.error(),
            batcher.tessellator.lyon_calls(),
        )
    }

    /// A finite coordinate past `f32` is refused at record with a geometry
    /// error before lyon reads it, on each route that tessellates (fill,
    /// stroke, dashed stroke, shader, mask blur), under a transform turned and
    /// stretched unevenly; the same path at an `f32` coordinate draws.
    #[test]
    fn a_path_coordinate_past_f32_is_refused_with_a_geometry_error() {
        use flui_painting::paint::{BlurStyle, DashPattern, MaskFilter, Shader};

        let path_through = |far: f64| {
            let mut path = Path::new();
            path.move_to(Point::new(0.0, 0.0));
            path.cubic_to(
                Point::new(far, 10.0),
                Point::new(20.0, 30.0),
                Point::new(40.0, 0.0),
            );
            path.close();
            path
        };
        let mut state = GpuStateStack::new();
        state.rotate(0.6);
        state.scale(3.0, 0.5);
        let stroke = Paint::stroke(Color::RED, 2.0).with_shared_edges(true);
        let mut dashed = stroke.clone();
        dashed.dash_pattern = Some(DashPattern::new(vec![4.0, 2.0], 0.0));
        let mut shaded = Paint::fill(Color::RED).with_shared_edges(true);
        shaded.shader = Some(Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(40.0, 0.0),
            [Color::RED, Color::BLUE],
            flui_painting::paint::TileMode::Clamp,
        ));
        let mut blurred = Paint::fill(Color::RED);
        blurred.mask_filter = MaskFilter::blur(BlurStyle::Normal, 2.0);

        for paint in [
            Paint::fill(Color::RED).with_shared_edges(true),
            stroke,
            dashed,
            shaded,
            blurred,
        ] {
            let budget = crate::record::budget::RecordingBudget::default_frame;
            let (error, lyon_calls) = record_path(&path_through(1.0e39), &paint, budget(), &state);
            assert!(
                matches!(
                    error,
                    Some(crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "path coordinate past f32"
                        }
                    ))
                ),
                "{:?} {:?}: {error:?}",
                paint.style,
                paint.dash_pattern
            );
            assert_eq!(lyon_calls, 0, "lyon read a coordinate past f32");

            let (error, lyon_calls) = record_path(&path_through(60.0), &paint, budget(), &state);
            assert!(error.is_none(), "{error:?}");
            // The mask of a blur is cut from tiles, and from triangles where they refuse the path.
            let is_tessellated = paint.mask_filter.is_none();
            assert_eq!(lyon_calls, u64::from(is_tessellated), "{paint:?}");
        }

        // Non-finite path coordinates (`NaN` and `INFINITY`) fault with
        // `GeometryError::NonFinite` before lyon reads them, and `draw_shadow`
        // shares the same pre-lyon finiteness and `f32::MAX` guard.
        let record_shadow = |path: &Path| {
            let mut batcher = DrawBatcher::new();
            let mut segment = Box::new(DrawSegment::new());
            let mut draw_order = Vec::new();
            let mut pool = SegmentPool::new();
            let mut ramps = crate::record::ramps::Ramps::default();
            let mut target = RecordTarget {
                segment: &mut segment,
                order: &mut draw_order,
                pool: &mut pool,
                ramps: &mut ramps,
                blends: crate::shaders::keys::BlendSources::Two,
            };
            batcher.draw_shadow(&mut target, &state, path, Color::BLACK, 4.0);
            (
                target.segment.budget.error(),
                batcher.tessellator.lyon_calls(),
            )
        };
        for non_finite in [f64::NAN, f64::INFINITY] {
            let bad = path_through(non_finite);
            for (error, calls) in [
                record_path(
                    &bad,
                    &Paint::fill(Color::RED),
                    crate::record::budget::RecordingBudget::default_frame(),
                    &state,
                ),
                record_shadow(&bad),
            ] {
                assert!(
                    matches!(
                        error,
                        Some(crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::NonFinite {
                                context: "path coordinate"
                            }
                        ))
                    ),
                    "{non_finite}: {error:?}"
                );
                assert_eq!(calls, 0);
            }
        }
        let (shadow_far, shadow_calls) = record_shadow(&path_through(1.0e39));
        assert!(matches!(
            shadow_far,
            Some(crate::record::command_ir::RecordError::Geometry(
                crate::error::GeometryError::Unrepresentable {
                    context: "path coordinate past f32"
                }
            ))
        ));
        assert_eq!(shadow_calls, 0);
    }

    /// A path with more commands than the frame's element budget has left is
    /// refused with a `Limit` before lyon reads it; one that fits draws.
    #[test]
    fn a_path_past_the_element_budget_is_refused_before_lyon() {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        for i in 1..200 {
            path.line_to(Point::new(f64::from(i), f64::from(i % 7)));
        }
        let state = GpuStateStack::new();
        let paint = Paint::stroke(Color::RED, 1.0).with_shared_edges(true);
        let commands = path.commands().len();

        let budget = crate::record::budget::RecordingBudget::new(usize::MAX, commands - 1);
        let (error, lyon_calls) = record_path(&path, &paint, budget, &state);
        assert!(
            matches!(
                error,
                Some(crate::record::command_ir::RecordError::Limit {
                    resource: "tessellated path commands",
                    ..
                })
            ),
            "{error:?}"
        );
        assert_eq!(
            lyon_calls, 0,
            "lyon tessellated a path the budget cannot hold"
        );

        let budget = crate::record::budget::RecordingBudget::default_frame();
        let (error, lyon_calls) = record_path(&path, &paint, budget, &state);
        assert!(error.is_none(), "{error:?}");
        assert_eq!(lyon_calls, 1);

        // `draw_shadow` enforces the same pre-lyon element budget on a path stretched too far
        // for tiles.
        let mut state = state;
        let stretch = flui_foundation::geometry::Matrix4::scaling(1.0 / 1024.0, 1024.0, 1.0);
        state.concat(&stretch, flui_layer::Motion::AtRest);
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        segment.budget = crate::record::budget::RecordingBudget::new(usize::MAX, commands - 1);
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        batcher.draw_shadow(&mut target, &state, &path, Color::BLACK, 0.25);
        assert!(matches!(
            target.segment.budget.error(),
            Some(crate::record::command_ir::RecordError::Limit {
                resource: "tessellated path commands",
                ..
            })
        ));
        assert_eq!(batcher.tessellator.lyon_calls(), 0);
    }

    /// A dashed stroke is cached under its pattern: the same dashes again are
    /// a hit, another pattern or the solid stroke of the same path a miss.
    #[test]
    fn a_dashed_stroke_is_cached_under_its_pattern() {
        use flui_painting::paint::DashPattern;

        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.cubic_to(
            Point::new(30.0, 40.0),
            Point::new(60.0, -40.0),
            Point::new(90.0, 0.0),
        );
        let solid = Paint::stroke(Color::RED, 3.0).with_shared_edges(true);
        let dashed = |intervals: Vec<f64>| {
            let mut paint = solid.clone();
            paint.dash_pattern = Some(DashPattern::new(intervals, 0.0));
            paint
        };
        let mut calls = |paint: &Paint| {
            let before = batcher.tessellator.lyon_calls();
            batcher.draw_path(&mut target, &state, &path, paint);
            batcher.tessellator.lyon_calls() - before
        };
        assert_eq!(calls(&dashed(vec![6.0, 4.0])), 1);
        assert_eq!(
            calls(&dashed(vec![6.0, 4.0])),
            0,
            "the same dashes are a hit"
        );
        assert_eq!(
            calls(&dashed(vec![6.0, 5.0])),
            1,
            "another pattern is a miss"
        );
        assert_eq!(calls(&solid), 1, "the solid stroke is a miss");
    }
}
