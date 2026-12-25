//! Gradient and shader-dispatch record methods: gradient_rect, radial_gradient_rect,
//! sweep_gradient_rect, shadow_rect, dispatch_shader.

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, Paint, Shader, TileMode};

use super::{
    super::{
        command_ir::{DrawRun, DrawSegment, MeshGradient, RecordError, ShaderFillPaint},
        effects::{
            gradient::pack_gradient_flags,
            gradient_header::{GRADIENT_KIND_SHIFT, GradientHeader},
        },
        ramps::{PackedRamp, StopEncoding},
        state_stack::GpuStateStack,
    },
    DrawBatcher, RecordTarget,
    shader_fills::{program_over, unit_in},
};

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
/// Names the gradient kind in its own overflow warning, so three callers can
/// share one implementation without losing which one fired.
///
/// Kept for `tracing`'s own message rather than as a `Display` type: the
/// warning is the only consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GradientKind {
    Linear,
    Radial,
    Sweep,
}

impl GradientKind {
    const fn operation(self) -> &'static str {
        match self {
            Self::Linear => "gradient_rect",
            Self::Radial => "radial_gradient_rect",
            Self::Sweep => "sweep_gradient_rect",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GradientPaintSpec<'a> {
    pub ramp: &'a PackedRamp,
    pub tile_mode: TileMode,
    pub geometry: ShaderGeometry<'a>,
    pub blend: BlendMode,
    pub single_coverage: crate::device::samples::SingleCoverage,
}

// The fragment shaders binary-search stops in O(log N). Allow rich multi-stop
// LUT/Oklab ramps (up to 8 stop-texture rows per draw) while bounding abuse.
pub(crate) const MAX_GRADIENT_STOPS: usize = 4096;

/// The rows of the gradient stop texture every device can create: the
/// `max_texture_dimension_2d` floor of WebGL2 and GLES 3.0, below which wgpu
/// reports no device.
pub(crate) const GRADIENT_STOP_TABLE_ROWS: u32 = 2048;

/// The stops a segment's table holds in [`GRADIENT_STOP_TABLE_ROWS`] rows,
/// so its upload at replay fits every device (`gradient_stop_rows`).
pub(crate) const GRADIENT_STOPS_PER_SEGMENT: usize = GRADIENT_STOP_TABLE_ROWS as usize
    * crate::shaders::keys::GRADIENT_STOP_ROW_BYTES
    / std::mem::size_of::<crate::record::effects::GradientStop>();

// Reduce only the phase in f64. The signed span is independent: reducing
// a complete turn modulo TAU would turn a real gradient into a solid stop.
fn packed_sweep_angles(start: f64, end: f64) -> Result<[f32; 2], crate::error::GeometryError> {
    use crate::error::GeometryError;
    if !start.is_finite() || !end.is_finite() {
        return Err(GeometryError::NonFinite {
            context: "gradient angle",
        });
    }
    let span = end - start;
    let phase = start.rem_euclid(std::f64::consts::TAU);
    let packed = [phase as f32, (phase + span) as f32];
    let packed_span = packed[1] - packed[0];
    if !span.is_finite()
        || !packed[1].is_finite()
        || !packed_span.is_finite()
        || (span != 0.0 && packed_span == 0.0)
    {
        return Err(GeometryError::Unrepresentable {
            context: "gradient angle span",
        });
    }
    Ok(packed)
}

// Compile the projection into a local affine parameter before narrowing.
// GPU subtraction of two distant endpoints loses small visible coordinates;
// t = a*x + b*y + c does not subtract those endpoints per fragment.
fn packed_linear_parameter(
    from: [f64; 2],
    to: [f64; 2],
    bounds: Rect<f64>,
) -> Result<[f32; 4], crate::error::GeometryError> {
    use crate::error::GeometryError;
    let start = [from[0] - bounds.left(), from[1] - bounds.top()];
    let delta = [to[0] - from[0], to[1] - from[1]];
    if start.iter().chain(delta.iter()).any(|v| !v.is_finite()) {
        return Err(GeometryError::NonFinite {
            context: "gradient projection",
        });
    }
    let scale = delta[0].abs().max(delta[1].abs());
    if scale == 0.0 {
        return Ok([0.0; 4]);
    }
    let normalized = [delta[0] / scale, delta[1] / scale];
    let norm = normalized[0] * normalized[0] + normalized[1] * normalized[1];
    // Preserve the existing small-direction solid-stop threshold.
    if scale <= 0.01 && scale * scale * norm <= 0.0001 {
        return Ok([0.0; 4]);
    }
    let a = (normalized[0] / norm) / scale;
    let b = (normalized[1] / norm) / scale;
    let c = -(start[0] * a + start[1] * b);
    let coefficients = [a, b, c];
    if coefficients
        .iter()
        .any(|&v| !v.is_finite() || !(v as f32).is_finite() || (v != 0.0 && v as f32 == 0.0))
    {
        return Err(GeometryError::Unrepresentable {
            context: "gradient projection",
        });
    }
    let packed = [a as f32, b as f32, c as f32, 0.0];
    // Each partial sum in the shader remains finite throughout the rectangle.
    let bound = f64::from(packed[0]).abs() * f64::from(bounds.width() as f32)
        + f64::from(packed[1]).abs() * f64::from(bounds.height() as f32)
        + f64::from(packed[2]).abs();
    if !bound.is_finite() || bound > f64::from(f32::MAX) * 0.5 {
        return Err(GeometryError::Unrepresentable {
            context: "gradient projection arithmetic",
        });
    }
    Ok(packed)
}

/// Both circles share a normalized, bounds-local coordinate system.
#[derive(Clone, Copy)]
struct PackedRadial {
    center: glam::Vec2,
    radius: f32,
    focal: [f32; 4],
}

fn packed_radial(
    shader: &Shader,
    bounds: Rect<f64>,
) -> Result<PackedRadial, crate::error::GeometryError> {
    use crate::error::GeometryError;
    let Shader::RadialGradient {
        center,
        radius,
        focal,
        focal_radius,
        ..
    } = shader
    else {
        return Err(GeometryError::Unrepresentable {
            context: "radial shader kind",
        });
    };
    let focal = focal.unwrap_or(*center);
    let r0 = focal_radius.unwrap_or(0.0);
    radial_circles(*center, *radius, focal, r0)?;
    let local = [
        center.dx - bounds.left(),
        center.dy - bounds.top(),
        focal.dx - bounds.left(),
        focal.dy - bounds.top(),
    ];
    let scale = local.iter().fold(
        bounds
            .width()
            .abs()
            .max(bounds.height().abs())
            .max(*radius)
            .max(r0),
        |scale, v| scale.max(v.abs()),
    );
    let scale = if scale == 0.0 { 1.0 } else { scale };
    let values = [
        local[0] / scale,
        local[1] / scale,
        *radius / scale,
        local[2] / scale,
        local[3] / scale,
        r0 / scale,
        scale.recip(),
    ];
    if values
        .iter()
        .any(|&v| !v.is_finite() || !(v as f32).is_finite() || (v != 0.0 && v as f32 == 0.0))
    {
        return Err(GeometryError::Unrepresentable {
            context: "radial normalization",
        });
    }
    let packed = values.map(|v| v as f32);
    let normalized_width = bounds.width() as f32 * packed[6];
    let normalized_height = bounds.height() as f32 * packed[6];
    if (bounds.width() != 0.0
        && (normalized_width == 0.0 || normalized_width - packed[3] == -packed[3]))
        || (bounds.height() != 0.0
            && (normalized_height == 0.0 || normalized_height - packed[4] == -packed[4]))
    {
        return Err(GeometryError::Unrepresentable {
            context: "radial fragment coordinates",
        });
    }
    let dx = packed[0] - packed[3];
    let dy = packed[1] - packed[4];
    let dr = packed[2] - packed[5];
    let a = dx * dx + dy * dy - dr * dr;
    let native_dx = values[0] - values[3];
    let native_dy = values[1] - values[4];
    let native_dr = values[2] - values[5];
    let native_a = native_dx * native_dx + native_dy * native_dy - native_dr * native_dr;
    // A collapsed circle difference or quadratic changes which equation is solved.
    if (native_dx != 0.0 && dx == 0.0)
        || (native_dy != 0.0 && dy == 0.0)
        || (native_dr != 0.0 && dr == 0.0)
        || (native_a != 0.0 && a == 0.0)
        || (native_a == 0.0 && a != 0.0)
        || (native_a > 0.0 && a < 0.0)
        || (native_a < 0.0 && a > 0.0)
        || !a.is_finite()
        || !(bounds.width() as f32 * packed[6]).is_finite()
        || !(bounds.height() as f32 * packed[6]).is_finite()
    {
        return Err(GeometryError::Unrepresentable {
            context: "radial equation",
        });
    }
    Ok(PackedRadial {
        center: glam::vec2(packed[0], packed[1]),
        radius: packed[2],
        focal: [packed[3], packed[4], packed[5], packed[6]],
    })
}

/// The two circles of a radial gradient: finite, neither radius negative,
/// and not one circle twice, which no `t` interpolates between.
fn radial_circles(
    center: flui_foundation::geometry::Offset<f64>,
    radius: f64,
    focal: flui_foundation::geometry::Offset<f64>,
    focal_radius: f64,
) -> Result<(), crate::error::GeometryError> {
    use crate::error::GeometryError;
    let coordinates = [
        center.dx,
        center.dy,
        focal.dx,
        focal.dy,
        radius,
        focal_radius,
    ];
    if coordinates.iter().any(|v| !v.is_finite()) {
        return Err(GeometryError::NonFinite {
            context: "radial circles",
        });
    }
    if radius < 0.0 || focal_radius < 0.0 {
        return Err(GeometryError::InvalidRadius);
    }
    if (radius != 0.0 && (radius.recip() as f32 == 0.0))
        || (focal_radius != 0.0 && (focal_radius.recip() as f32 == 0.0))
    {
        return Err(GeometryError::Unrepresentable {
            context: "radial normalization",
        });
    }
    if focal == center && focal_radius == radius && focal_radius != 0.0 {
        return Err(GeometryError::Unrepresentable {
            context: "coincident radial circles",
        });
    }
    Ok(())
}

/// A value the instance carries as `f32`: finite, and not a nonzero value
/// that narrows to zero.
fn packs_to_f32(value: f64) -> Result<(), crate::error::GeometryError> {
    use crate::error::GeometryError;
    if !value.is_finite() {
        Err(GeometryError::NonFinite {
            context: "gradient payload",
        })
    } else if !(value as f32).is_finite() || (value != 0.0 && value as f32 == 0.0) {
        Err(GeometryError::Unrepresentable {
            context: "gradient payload",
        })
    } else {
        Ok(())
    }
}

/// The one rule a gradient meets before any route draws it, whatever
/// geometry it covers: a radial gradient's circles and a sweep's angles, since
/// a ramp's stops hold by themselves ([`flui_painting::styling::ColorRamp`]). A
/// shape's or a path's fill ([`DrawBatcher::dispatch_shader`]), a
/// mask-blurred fill and a shader mask (`FramePainter::begin_shader_mask`)
/// all admit a gradient through this rule, and [`validate_gradient_payload`]
/// then packs the coordinates against the bounds drawn.
/// A shader that is not a gradient passes.
pub(crate) fn gradient_rule(shader: &Shader) -> Result<(), crate::error::GeometryError> {
    match shader {
        Shader::RadialGradient {
            center,
            radius,
            focal,
            focal_radius,
            ..
        } => radial_circles(
            *center,
            *radius,
            focal.unwrap_or(*center),
            focal_radius.unwrap_or(0.0),
        ),
        Shader::SweepGradient {
            start_angle,
            end_angle,
            ..
        } => packed_sweep_angles(*start_angle, *end_angle).map(|_| ()),
        _ => Ok(()),
    }
}

// Validate the payload before stop storage or a destination-read segment is admitted.
// Coordinates are rebased in f64 first: a large logical origin is not itself
// an unrepresentable local gradient.
pub(crate) fn validate_gradient_payload(
    shader: &Shader,
    bounds: Rect<f64>,
) -> Result<(), crate::error::GeometryError> {
    gradient_rule(shader)?;
    if !matches!(
        shader,
        Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. }
    ) {
        return Ok(());
    }
    packs_to_f32(bounds.width())?;
    packs_to_f32(bounds.height())?;
    match shader {
        Shader::LinearGradient { from, to, .. } => {
            packed_linear_parameter([from.dx, from.dy], [to.dx, to.dy], bounds).map(|_| ())
        }
        Shader::RadialGradient { .. } => packed_radial(shader, bounds).map(|_| ()),
        Shader::SweepGradient { center, .. } => {
            packs_to_f32(center.dx - bounds.left())?;
            packs_to_f32(center.dy - bounds.top())
        }
        _ => Ok(()),
    }
}

/// A gradient's geometry in the coordinates of a box, from its top-left, as
/// `gradients/parameter.wgsl` reads it.
pub(super) struct PackedGeometry {
    /// `0` for a linear gradient, `1` for a radial and `2` for a sweep.
    pub(super) kind: u32,
    pub(super) tile_mode: TileMode,
    pub(super) geometry: [f32; 4],
    /// A radial gradient's first circle.
    pub(super) focal: [f32; 4],
}

/// `shader`'s geometry over `bounds`, one [`validate_gradient_payload`] admits there; `None`
/// for a shader that is no gradient.
pub(super) fn packed_geometry(
    shader: &Shader,
    bounds: Rect<f64>,
) -> Result<Option<PackedGeometry>, crate::error::GeometryError> {
    validate_gradient_payload(shader, bounds)?;
    let packed = |kind, tile_mode: &TileMode, geometry, focal| {
        Ok(Some(PackedGeometry {
            kind,
            tile_mode: *tile_mode,
            geometry,
            focal,
        }))
    };
    match shader {
        Shader::LinearGradient {
            from,
            to,
            tile_mode,
            ..
        } => {
            let line = packed_linear_parameter([from.dx, from.dy], [to.dx, to.dy], bounds)?;
            packed(0, tile_mode, line, [0.0; 4])
        }
        Shader::RadialGradient { tile_mode, .. } => {
            let circles = packed_radial(shader, bounds)?;
            let second = [circles.center.x, circles.center.y, circles.radius, 0.0];
            packed(1, tile_mode, second, circles.focal)
        }
        Shader::SweepGradient {
            center,
            start_angle,
            end_angle,
            tile_mode,
            ..
        } => {
            let [start, end] = packed_sweep_angles(*start_angle, *end_angle)?;
            let (x, y) = (center.dx - bounds.left(), center.dy - bounds.top());
            packed(2, tile_mode, [x as f32, y as f32, start, end], [0.0; 4])
        }
        _ => Ok(None),
    }
}

/// Where the stops of a gradient stand among a segment's, and how its shaders read them.
#[derive(Clone, Copy)]
pub(super) struct PlacedRamp {
    first_stop: usize,
    count: u32,
    encoding: StopEncoding,
}

/// Where the header of a gradient and its stops stand among a segment's stops.
#[derive(Clone, Copy)]
pub(super) struct PlacedHeader {
    pub(super) ramp: PlacedRamp,
    pub(super) header: u32,
}

/// The stops a header names.
pub(super) enum HeaderRamp<'a> {
    /// They go before it.
    New(&'a PackedRamp),
    /// They stand in the table already.
    Placed(PlacedRamp),
}

/// Adds the header of the gradient of `ramp`, whose geometry in a box of `box_size` is
/// `packed`, to the segment's stops, for vertices placed in a space of which a unit goes
/// `scale` in that box. `None` where they do not fit, which they do in a segment just begun.
pub(super) fn place_header(
    segment: &mut DrawSegment,
    ramp: &HeaderRamp<'_>,
    packed: &PackedGeometry,
    box_size: [f32; 2],
    scale: f32,
) -> Option<PlacedHeader> {
    let table = &mut segment.current_gradient_stops;
    let added = match ramp {
        HeaderRamp::New(ramp) => ramp.len(),
        HeaderRamp::Placed(_) => 0,
    };
    if table.len() + added + GradientHeader::STOPS > GRADIENT_STOPS_PER_SEGMENT {
        return None;
    }
    let ramp = match *ramp {
        HeaderRamp::New(ramp) => {
            let first_stop = table.len();
            ramp.append_to(table, &mut segment.budget);
            PlacedRamp {
                first_stop,
                count: ramp.count(),
                encoding: ramp.encoding(),
            }
        }
        HeaderRamp::Placed(placed) => placed,
    };
    let header = table.len();
    let entry = GradientHeader {
        scale,
        box_size,
        flags: (pack_gradient_flags(packed.tile_mode, ramp.encoding)
            | (packed.kind << GRADIENT_KIND_SHIFT)) as f32,
        stop_count: ramp.count as f32,
        stops_back: (header - ramp.first_stop) as f32,
        padding: [0.0; 2],
        geometry: packed.geometry,
        focal: packed.focal,
    };
    table.extend_from_slice(&mut segment.budget, &entry.into_stops());
    Some(PlacedHeader {
        ramp,
        header: header as u32,
    })
}

/// Whether `shader` has no more stops than a draw may and meets [`gradient_rule`]; the error is
/// `segment`'s where it does not.
fn admits_gradient(segment: &mut DrawSegment, shader: &Shader) -> bool {
    let stops = shader.ramp().map_or(0, |ramp| ramp.stops().len());
    if stops > MAX_GRADIENT_STOPS {
        segment.record_limit("gradient stops per draw", stops, MAX_GRADIENT_STOPS);
        return false;
    }
    if let Err(error) = gradient_rule(shader) {
        segment.budget.record_error(RecordError::Geometry(error));
        return false;
    }
    true
}

/// Adds the stops of `shader`, a gradient or a colour, to the open segment for a mesh of about
/// `pixels` pixels that reads it at points of `bounds`, or to the next segment where they do not
/// fit in this. `None`, and nothing is recorded, for a gradient that cannot be drawn, which the
/// segment is told.
pub(super) fn place_mesh_gradient(
    target: &mut RecordTarget<'_>,
    shader: &Shader,
    bounds: Rect<f64>,
    pixels: f64,
) -> Option<MeshGradient> {
    if !admits_gradient(target.segment, shader) {
        return None;
    }
    let packed = match packed_geometry(shader, bounds) {
        // A colour stands at every place along a line of no length.
        Ok(packed) => packed.unwrap_or(PackedGeometry {
            kind: 0,
            tile_mode: TileMode::Clamp,
            geometry: [0.0; 4],
            focal: [0.0; 4],
        }),
        Err(error) => {
            (target.segment.budget).record_error(RecordError::Geometry(error));
            return None;
        }
    };
    // The alpha of the paint scales the mesh as its colours leave it (`ShaderFill::opacity`).
    let ramp = (target.ramps).pack(shader, 1.0, pixels, &target.segment.budget)?;
    let held = target.segment.current_gradient_stops.len();
    if held + ramp.len() > GRADIENT_STOPS_PER_SEGMENT {
        target.seal();
    }
    let segment = &mut *target.segment;
    let first_stop = segment.current_gradient_stops.len() as u32;
    ramp.append_to(&mut segment.current_gradient_stops, &mut segment.budget);
    Some(MeshGradient {
        first_stop,
        stop_count: ramp.count(),
        flags: pack_gradient_flags(packed.tile_mode, ramp.encoding())
            | (packed.kind << GRADIENT_KIND_SHIFT),
        box_size: [bounds.width() as f32, bounds.height() as f32],
        geometry: packed.geometry,
        focal: packed.focal,
    })
}

/// Checked indexing for the immutable table; failures remain authoritative at seal.
fn reserve_gradient_stops(
    segment: &mut DrawSegment,
    kind: GradientKind,
    stops: &PackedRamp,
) -> Option<u32> {
    if stops.len() > MAX_GRADIENT_STOPS {
        segment.record_limit("gradient stops per draw", stops.len(), MAX_GRADIENT_STOPS);
        return None;
    }
    let current_len = segment.current_gradient_stops.len();
    let Some(total) = current_len.checked_add(stops.len()) else {
        segment.record_limit(kind.operation(), usize::MAX, u32::MAX as usize);
        return None;
    };
    if total > u32::MAX as usize {
        segment.record_limit(kind.operation(), total, u32::MAX as usize);
        return None;
    }
    Some(current_len as u32)
}

/// What a shader-painted primitive covers.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ShaderGeometry<'a> {
    /// The instance's own rounded box over its bounds, with per-corner
    /// horizontal and vertical semi-axes `[tl, tr, br, bl]` (0.0 = sharp).
    /// Its SDF supplies the edge coverage.
    RoundedBox {
        radii_x: [f32; 4],
        radii_y: [f32; 4],
    },
    /// Triangles in the local space of the draw, inside its bounds, except
    /// a fragment program's fill past its box ([`DrawBatcher::fill_past_box`]).
    /// The triangles are the coverage; the gradient is evaluated where they
    /// land.
    Mesh {
        positions: &'a [[f32; 2]],
        indices: &'a [u32],
    },
}

impl ShaderGeometry<'_> {
    /// A rounded box whose corners are circular with these per-corner radii.
    #[must_use]
    pub(crate) const fn circular(radii: [f32; 4]) -> Self {
        Self::RoundedBox {
            radii_x: radii,
            radii_y: radii,
        }
    }
}

/// Bit 31 of an instance's stop-count word: the instance covers a mesh, so
/// its rounded box contributes no edge (`gradientEdgeCoverage` in
/// `include/coverage.wgsl`). Stop counts never reach it: they are at most
/// [`MAX_GRADIENT_STOPS`].
const GRADIENT_MESH_BIT: u32 = 1 << 31;

struct GradientCoverage {
    corner_radii: [f32; 4],
    corner_radii_y: [f32; 4],
    stop_word: u32,
    mesh: Option<std::ops::Range<u32>>,
}

/// The corner radii and stop-count word an instance of `geometry` carries,
/// and the mesh range its run draws. A mesh enters `segment` in the
/// instance's unit-square coordinates, the space its quad corners use.
///
/// `None` when the recording budget refused the mesh.
fn gradient_coverage(
    segment: &mut DrawSegment,
    geometry: ShaderGeometry<'_>,
    bounds: Rect<f64>,
    stop_count: u32,
) -> Option<GradientCoverage> {
    match geometry {
        ShaderGeometry::RoundedBox { radii_x, radii_y } => Some(GradientCoverage {
            corner_radii: radii_x,
            corner_radii_y: radii_y,
            stop_word: stop_count,
            mesh: None,
        }),
        ShaderGeometry::Mesh { positions, indices } => {
            let unit = positions.iter().map(|&position| unit_in(bounds, position));
            let mesh = segment.append_gradient_mesh(unit, indices)?;
            Some(GradientCoverage {
                corner_radii: [0.0; 4],
                corner_radii_y: [0.0; 4],
                stop_word: stop_count | GRADIENT_MESH_BIT,
                mesh: Some(mesh),
            })
        }
    }
}

impl DrawBatcher {
    /// Record a linear gradient over `geometry`.
    ///
    /// `clip_id` is the slot `state`'s clip already holds in `segment`'s clip
    /// table, interned by the caller, which is the one that can seal. No
    /// draw-order slot is consumed: gradient instances are instanced (no
    /// tessellation, no non-`SrcOver` seal).
    pub(crate) fn draw_gradient_rect(
        segment: &mut DrawSegment,
        clip_id: u32,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        linear_parameter: [f32; 4],
        paint: GradientPaintSpec<'_>,
    ) {
        let GradientPaintSpec {
            ramp,
            tile_mode,
            geometry,
            blend,
            single_coverage,
        } = paint;
        if segment.recording_result().is_err() {
            return;
        }

        use crate::record::instancing::LinearGradientInstance;

        let Some(stop_offset) = reserve_gradient_stops(segment, GradientKind::Linear, ramp) else {
            return;
        };
        let Some(GradientCoverage {
            corner_radii,
            corner_radii_y,
            stop_word,
            mesh,
        }) = gradient_coverage(segment, geometry, bounds, ramp.count())
        else {
            return;
        };
        ramp.append_to(&mut segment.current_gradient_stops, &mut segment.budget);

        let instance = LinearGradientInstance::new(
            [
                (bounds.left() as f32),
                (bounds.top() as f32),
                (bounds.width() as f32),
                (bounds.height() as f32),
            ],
            linear_parameter,
            corner_radii,
            stop_word,
        )
        .with_corner_radii_y(corner_radii_y)
        .with_stop_offset(stop_offset)
        .with_transform(
            glam::DMat4::from_cols_array(&state.current_transform_matrix().m),
            [bounds.left(), bounds.top()],
        )
        .with_clip_id(clip_id)
        .with_flags(
            pack_gradient_flags(tile_mode, ramp.encoding())
                | crate::record::effects::gradient::weighted_mode_flags(blend),
        );

        let _ = segment
            .linear_gradient_batch
            .add_budgeted(&mut segment.budget, instance);
        DrawSegment::push_gradient_run(
            &mut segment.budget,
            &mut segment.linear_gradient_runs,
            state.current_scissor(),
            blend,
            mesh,
            single_coverage,
        );
        segment.record_run(
            DrawRun::LinearGradient(
                segment.linear_gradient_batch.len().saturating_sub(1)
                    ..segment.linear_gradient_batch.len(),
            ),
            state.clip_chain_ref(),
        );
    }

    /// Record a radial gradient over `geometry`, its clip interned as
    /// [`Self::draw_gradient_rect`] takes it.
    fn draw_radial_gradient_rect(
        segment: &mut DrawSegment,
        clip_id: u32,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        radial: PackedRadial,
        paint: GradientPaintSpec<'_>,
    ) {
        let GradientPaintSpec {
            ramp,
            tile_mode,
            geometry,
            blend,
            single_coverage,
        } = paint;
        if segment.recording_result().is_err() {
            return;
        }

        use crate::record::instancing::RadialGradientInstance;

        let Some(stop_offset) = reserve_gradient_stops(segment, GradientKind::Radial, ramp) else {
            return;
        };
        let Some(GradientCoverage {
            corner_radii,
            corner_radii_y,
            stop_word,
            mesh,
        }) = gradient_coverage(segment, geometry, bounds, ramp.count())
        else {
            return;
        };
        ramp.append_to(&mut segment.current_gradient_stops, &mut segment.budget);

        let instance = RadialGradientInstance::new(
            [
                (bounds.left() as f32),
                (bounds.top() as f32),
                (bounds.width() as f32),
                (bounds.height() as f32),
            ],
            radial.center,
            radial.radius,
            corner_radii,
            stop_word,
        )
        .with_corner_radii_y(corner_radii_y)
        .with_focal(radial.focal)
        .with_stop_offset(stop_offset)
        .with_transform(
            glam::DMat4::from_cols_array(&state.current_transform_matrix().m),
            [bounds.left(), bounds.top()],
        )
        .with_clip_id(clip_id)
        .with_flags(
            pack_gradient_flags(tile_mode, ramp.encoding())
                | crate::record::effects::gradient::weighted_mode_flags(blend),
        );

        let _ = segment
            .radial_gradient_batch
            .add_budgeted(&mut segment.budget, instance);
        DrawSegment::push_gradient_run(
            &mut segment.budget,
            &mut segment.radial_gradient_runs,
            state.current_scissor(),
            blend,
            mesh,
            single_coverage,
        );
        segment.record_run(
            DrawRun::RadialGradient(
                segment.radial_gradient_batch.len().saturating_sub(1)
                    ..segment.radial_gradient_batch.len(),
            ),
            state.clip_chain_ref(),
        );
    }

    /// Record a sweep (angular/conic) gradient over `geometry`, its clip
    /// interned as [`Self::draw_gradient_rect`] takes it.
    pub(crate) fn draw_sweep_gradient_rect(
        segment: &mut DrawSegment,
        clip_id: u32,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        sweep: (glam::Vec2, [f32; 2]),
        paint: GradientPaintSpec<'_>,
    ) {
        let (center, [start_angle, end_angle]) = sweep;
        let GradientPaintSpec {
            ramp,
            tile_mode,
            geometry,
            blend,
            single_coverage,
        } = paint;
        if segment.recording_result().is_err() {
            return;
        }

        use crate::record::instancing::SweepGradientInstance;

        let Some(stop_offset) = reserve_gradient_stops(segment, GradientKind::Sweep, ramp) else {
            return;
        };
        let Some(GradientCoverage {
            corner_radii,
            corner_radii_y,
            stop_word,
            mesh,
        }) = gradient_coverage(segment, geometry, bounds, ramp.count())
        else {
            return;
        };
        ramp.append_to(&mut segment.current_gradient_stops, &mut segment.budget);

        let instance = SweepGradientInstance::new(
            [
                (bounds.left() as f32),
                (bounds.top() as f32),
                (bounds.width() as f32),
                (bounds.height() as f32),
            ],
            center,
            start_angle,
            end_angle,
            corner_radii,
            stop_word,
        )
        .with_corner_radii_y(corner_radii_y)
        .with_stop_offset(stop_offset)
        .with_transform(
            glam::DMat4::from_cols_array(&state.current_transform_matrix().m),
            [bounds.left(), bounds.top()],
        )
        .with_clip_id(clip_id)
        .with_flags(
            pack_gradient_flags(tile_mode, ramp.encoding())
                | crate::record::effects::gradient::weighted_mode_flags(blend),
        );

        let _ = segment
            .sweep_gradient_batch
            .add_budgeted(&mut segment.budget, instance);
        DrawSegment::push_gradient_run(
            &mut segment.budget,
            &mut segment.sweep_gradient_runs,
            state.current_scissor(),
            blend,
            mesh,
            single_coverage,
        );
        segment.record_run(
            DrawRun::SweepGradient(
                segment.sweep_gradient_batch.len().saturating_sub(1)
                    ..segment.sweep_gradient_batch.len(),
            ),
            state.clip_chain_ref(),
        );
    }

    /// Dispatch a shader paint over `geometry` — a filled rect/rrect/circle's
    /// rounded box, or a tessellated path's mesh — to the correct gradient
    /// pipeline, or divert to an isolated `DrawItem::AdvancedShape` when the device
    /// mixes the mode of the paint with a copy of what is under it.
    ///
    /// Returns `true` if the shader was handled; `false` means fall through to
    /// solid-color fill. [`Self::shades_with_gradient_pipeline`] answers the
    /// same question before a caller tessellates.
    ///
    /// Under a mode the device draws in place ([`BlendSources::draws_in_place`](crate::shaders::keys::BlendSources::draws_in_place)) the instance is
    /// a draw of the open segment and its run carries `paint.blend_mode`, which keys the
    /// pipeline. Under another:
    ///   1. The current segment is sealed, so prior content lands
    ///      on the surface before the backdrop is copied.
    ///   2. The gradient instance and its stops are isolated in a fresh
    ///      `DrawSegment` with stop offsets relative to that fresh buffer.
    ///   3. The `DrawSegment` is wrapped in `DrawItem::AdvancedShape` and pushed
    ///      onto the draw order, where `flush_advanced_layer` picks it up at replay.
    ///
    /// # AA note
    ///
    /// A rounded box is shader-AA (analytic SDF). A mesh's coverage is its
    /// triangles, smoothed by the four-sample pass it draws in (ADR-0454 §2).
    ///
    /// The paint style is the caller's: a rounded box is a fill, a mesh is
    /// whatever outline the caller tessellated.
    ///
    /// # Arguments
    /// * `target`: the open segment, the draw order and the segment pool
    /// * `state`: read-only transform/scissor queries
    /// * `bounds`: local-space bounds of the geometry; a mesh lies inside
    /// * `paint`: paint carrying the shader
    /// * `geometry`: the rounded box or mesh the shader covers
    pub(crate) fn dispatch_shader(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        bounds: Rect<f64>,
        paint: &Paint,
        geometry: ShaderGeometry<'_>,
    ) -> bool {
        if target.segment.recording_result().is_err() {
            return true;
        }

        let Some(shader) = &paint.shader else {
            return false;
        };
        let empty_mesh = matches!(
            geometry,
            ShaderGeometry::Mesh { indices, .. }
                if indices.is_empty() || bounds.width() <= 0.0 || bounds.height() <= 0.0
        );

        // A box's coverage goes through the grid (ADR-0425 §4). A gradient's points and an
        // image shader's matrix are local coordinates that each carrier computes against the
        // box it is handed, and a fragment program is told the box its `uv` spans, so stops,
        // texels and `uv` stay where they were recorded while the box takes its fitted edges.
        // A mesh has no edge parallel to an axis.
        let recorded = bounds;
        let bounds = match geometry {
            ShaderGeometry::RoundedBox { .. } => state
                .fit_edges(bounds)
                .map_or(bounds, |fitted| fitted.local()),
            ShaderGeometry::Mesh { .. } => bounds,
        };

        let fill = match shader {
            Shader::Image(image) => Some(ShaderFillPaint::Image(image.clone())),
            Shader::Fragment(program) => Some(program_over(bounds, recorded, program)),
            _ => None,
        };
        if let Some(fill) = fill {
            if !empty_mesh {
                Self::dispatch_shader_fill(target.segment, state, bounds, paint, geometry, fill);
            }
            return true;
        }

        if !admits_gradient(target.segment, shader) {
            return true;
        }
        if empty_mesh {
            // No triangle has area: nothing to paint, and nothing to fall back to.
            return true;
        }
        if let Err(error) = validate_gradient_payload(shader, bounds) {
            target
                .segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(error));
            return true;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        // The geometry validator uses f64; the instance affine is an f32 ABI.
        // A finite root bound does not imply its individual coefficients survive
        // packing (a huge scale can be cancelled by tiny local geometry).
        for coefficient in [
            matrix.x_axis.x,
            matrix.x_axis.y,
            matrix.y_axis.x,
            matrix.y_axis.y,
            matrix.w_axis.x,
            matrix.w_axis.y,
        ] {
            let packed = coefficient as f32;
            if !packed.is_finite() || (coefficient != 0.0 && packed == 0.0) {
                target.segment.budget.record_error(
                    crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "gradient affine coefficient",
                        },
                    ),
                );
                return true;
            }
        }
        let transformed = match crate::record::clip_geometry::ValidatedAffine::try_new(matrix)
            .and_then(|affine| affine.map_bounds(bounds))
        {
            Ok(Some(bounds)) => bounds,
            Ok(None) => return true,
            Err(error) => {
                target
                    .segment
                    .budget
                    .record_error(crate::record::command_ir::RecordError::Geometry(error));
                return true;
            }
        };

        // The paint's alpha scales the shader as it scales an image shader
        // or a fragment program (`ShaderFill::opacity`); scaling each
        // stop's alpha is exact in every interpolation space.
        let (across, down) = (matrix.x_axis.truncate(), matrix.y_axis.truncate());
        let pixels = bounds.width() * bounds.height() * across.cross(down).z.abs();
        let opacity = paint.color.alpha_f32();
        let budget = &target.segment.budget;
        let Some(ramp) = target.ramps.pack(shader, opacity, pixels, budget) else {
            return false;
        };

        // The rebased origin is an f32 instance attribute as well.
        let origin = matrix * glam::dvec4(bounds.left(), bounds.top(), 0.0, 1.0);
        for coordinate in [origin.x, origin.y] {
            let packed = coordinate as f32;
            if !packed.is_finite() || (coordinate != 0.0 && packed == 0.0) {
                target.segment.budget.record_error(
                    crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "gradient rebased origin",
                        },
                    ),
                );
                return true;
            }
        }

        let single_coverage = match geometry {
            ShaderGeometry::Mesh { .. } => {
                Self::classify_tessellated_coverage(paint, state, target.blends)
            }
            ShaderGeometry::RoundedBox { .. } => crate::device::samples::SingleCoverage::NotNeeded,
        };
        let draw = |recorded_into: &mut DrawSegment, clip_id: u32, blend: BlendMode| -> bool {
            match shader {
                Shader::Solid { .. } => {
                    Self::draw_gradient_rect(
                        recorded_into,
                        clip_id,
                        state,
                        bounds,
                        [0.0; 4],
                        GradientPaintSpec {
                            ramp: &ramp,
                            tile_mode: TileMode::Clamp,
                            geometry,
                            blend,
                            single_coverage,
                        },
                    );
                }
                Shader::LinearGradient {
                    from,
                    to,
                    tile_mode,
                    ..
                } => {
                    let parameter =
                        packed_linear_parameter([from.dx, from.dy], [to.dx, to.dy], bounds)
                            .expect("BUG: linear parameter validated before recording");
                    Self::draw_gradient_rect(
                        recorded_into,
                        clip_id,
                        state,
                        bounds,
                        parameter,
                        GradientPaintSpec {
                            ramp: &ramp,
                            tile_mode: *tile_mode,
                            geometry,
                            blend,
                            single_coverage,
                        },
                    );
                }
                Shader::RadialGradient { tile_mode, .. } => {
                    let radial = packed_radial(shader, bounds)
                        .expect("BUG: radial circles validated before recording");
                    Self::draw_radial_gradient_rect(
                        recorded_into,
                        clip_id,
                        state,
                        bounds,
                        radial,
                        GradientPaintSpec {
                            ramp: &ramp,
                            tile_mode: *tile_mode,
                            geometry,
                            blend,
                            single_coverage,
                        },
                    );
                }
                Shader::SweepGradient {
                    center,
                    start_angle,
                    end_angle,
                    tile_mode,
                    ..
                } => {
                    let c = glam::Vec2::new(
                        (center.dx - bounds.left()) as f32,
                        (center.dy - bounds.top()) as f32,
                    );
                    let angles = packed_sweep_angles(*start_angle, *end_angle)
                        .expect("BUG: sweep angles validated before recording");
                    Self::draw_sweep_gradient_rect(
                        recorded_into,
                        clip_id,
                        state,
                        bounds,
                        (c, angles),
                        GradientPaintSpec {
                            ramp: &ramp,
                            tile_mode: *tile_mode,
                            geometry,
                            blend,
                            single_coverage,
                        },
                    );
                }
                _ => return false,
            }
            true
        };
        if target.blends.draws_in_place(paint.blend_mode) {
            // A segment's stops are one texture at replay, whose rows no
            // device keeps below `GRADIENT_STOP_TABLE_ROWS`: a draw that
            // would overflow them opens the next segment instead.
            if target
                .segment
                .current_gradient_stops
                .len()
                .saturating_add(ramp.len())
                > GRADIENT_STOPS_PER_SEGMENT
            {
                target.seal();
            }
            let clip_id = Self::intern_state_clip(target, state);
            return draw(target.segment, clip_id, paint.blend_mode);
        }
        target.seal();
        // The isolated segment charges the frame budget like any other: it
        // hands its charges and first failure back, so a refused gradient
        // fails the frame and every advanced draw counts toward one cap. Its
        // clip table starts empty, so the clip is admitted without a seal.
        let (isolated, drawn) = target.segment.record_sibling(|isolated| {
            let clip_id = if state.has_sdf_clip() {
                isolated.clip_table.intern(state.active_clip()).unwrap_or(0)
            } else {
                0
            };
            draw(isolated, clip_id, BlendMode::SrcOver)
        });
        if drawn {
            target
                .order
                .push(crate::record::command_ir::DrawItem::AdvancedShape(
                    crate::record::command_ir::AdvancedShapeOp {
                        segment: isolated.seal(),
                        mode: paint.blend_mode,
                        device_bounds: transformed,
                        stage: None,
                    },
                ));
        }
        drawn
    }

    /// Whether [`Self::dispatch_shader`] paints `paint` through a gradient
    /// pipeline rather than declining it to the solid route, so a caller can
    /// decide before tessellating for it.
    pub(super) fn shades_with_gradient_pipeline(paint: &Paint) -> bool {
        let Some(shader) = &paint.shader else {
            return false;
        };
        match shader {
            Shader::Solid { .. }
            | Shader::Fragment(_)
            | Shader::LinearGradient { .. }
            | Shader::RadialGradient { .. }
            | Shader::SweepGradient { .. } => true,
            Shader::Image(img) => img.image.is_some(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
