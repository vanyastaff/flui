//! A gradient's geometry in the coordinates of the box it is drawn over, narrowed to the `f32`
//! values its shaders read.
//!
//! What does not survive the narrowing is an error here, before a stop is stored or a segment
//! that reads the destination is opened. Coordinates are rebased in `f64` first: a large logical
//! origin is not itself an unrepresentable local gradient.

use flui_foundation::geometry::{Offset, Rect};
use flui_painting::paint::{Shader, TileMode};

use crate::error::GeometryError;

/// The equation a gradient solves for the place of a point along its stops, numbered as
/// `gradients/header.wgsl` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(in crate::record::batches) enum GradientKind {
    Linear = 0,
    Radial = 1,
    Sweep = 2,
}

/// Whether `value` stays a finite `f32`, and one that is not zero stays so.
pub(super) fn survives_f32(value: f64) -> bool {
    let narrowed = value as f32;
    narrowed.is_finite() && (value == 0.0 || narrowed != 0.0)
}

// Reduce only the phase in f64. The signed span is independent: reducing
// a complete turn modulo TAU would turn a real gradient into a solid stop.
fn packed_sweep_angles(start: f64, end: f64) -> Result<[f32; 2], GeometryError> {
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
) -> Result<[f32; 4], GeometryError> {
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
    if coefficients.iter().any(|&v| !survives_f32(v)) {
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

/// The two circles of a radial gradient in one normalized, bounds-local coordinate system.
struct PackedCircles {
    /// Centre and radius of the circle the gradient ends on; the last is zero.
    second: [f32; 4],
    /// Centre and radius of the circle it starts from, then the inverse coordinate scale.
    first: [f32; 4],
}

/// The `second` circle and the `first` over `bounds`, both ones [`radial_circles`] admits.
fn packed_radial(
    (center, radius): (Offset<f64>, f64),
    (focal, r0): (Offset<f64>, f64),
    bounds: Rect<f64>,
) -> Result<PackedCircles, GeometryError> {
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
            .max(radius)
            .max(r0),
        |scale, v| scale.max(v.abs()),
    );
    let scale = if scale == 0.0 { 1.0 } else { scale };
    let values = [
        local[0] / scale,
        local[1] / scale,
        radius / scale,
        local[2] / scale,
        local[3] / scale,
        r0 / scale,
        scale.recip(),
    ];
    if values.iter().any(|&v| !survives_f32(v)) {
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
    let [cx, cy, radius, fx, fy, focal_radius, inverse_scale] = packed;
    Ok(PackedCircles {
        second: [cx, cy, radius, 0.0],
        first: [fx, fy, focal_radius, inverse_scale],
    })
}

/// The two circles of a radial gradient: finite, neither radius negative,
/// and not one circle twice, which no `t` interpolates between.
fn radial_circles(
    center: Offset<f64>,
    radius: f64,
    focal: Offset<f64>,
    focal_radius: f64,
) -> Result<(), GeometryError> {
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
fn packs_to_f32(value: f64) -> Result<f32, GeometryError> {
    if !value.is_finite() {
        Err(GeometryError::NonFinite {
            context: "gradient payload",
        })
    } else if !survives_f32(value) {
        Err(GeometryError::Unrepresentable {
            context: "gradient payload",
        })
    } else {
        Ok(value as f32)
    }
}

/// The one rule a gradient meets before any route draws it, whatever
/// geometry it covers: a radial gradient's circles and a sweep's angles, since
/// a ramp's stops hold by themselves ([`flui_painting::styling::ColorRamp`]). A
/// shape's or a path's fill (`DrawBatcher::dispatch_shader`), a
/// mask-blurred fill and a shader mask (`FramePainter::begin_shader_mask`)
/// all admit a gradient through this rule, and [`validate_gradient_payload`]
/// then packs the coordinates against the bounds drawn.
/// A shader that is not a gradient passes.
pub(crate) fn gradient_rule(shader: &Shader) -> Result<(), GeometryError> {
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

/// Whether [`packed_geometry`] admits `shader` over `bounds`.
pub(crate) fn validate_gradient_payload(
    shader: &Shader,
    bounds: Rect<f64>,
) -> Result<(), GeometryError> {
    packed_geometry(shader, bounds).map(|_| ())
}

/// A gradient's geometry in the coordinates of a box, from its top-left, as
/// `gradients/parameter.wgsl` reads it.
pub(in crate::record::batches) struct PackedGeometry {
    pub(in crate::record::batches) kind: GradientKind,
    pub(in crate::record::batches) tile_mode: TileMode,
    /// A linear gradient's coefficients, a radial's second circle, a sweep's centre and angles.
    pub(in crate::record::batches) geometry: [f32; 4],
    /// A radial gradient's first circle and inverse coordinate scale.
    pub(in crate::record::batches) focal: [f32; 4],
}

impl PackedGeometry {
    /// The geometry of one colour, which stands at every place along a line of no length.
    pub(super) const ONE_COLOR: Self = Self {
        kind: GradientKind::Linear,
        tile_mode: TileMode::Clamp,
        geometry: [0.0; 4],
        focal: [0.0; 4],
    };

    /// Whether every point has a colour: a decal has none past its ends, and between two circles
    /// apart from each other there are points no circle passes through.
    pub(super) fn colours_every_point(&self) -> bool {
        let is_spread = match self.kind {
            GradientKind::Linear | GradientKind::Sweep => true,
            GradientKind::Radial => {
                let ([x, y, ..], [from_x, from_y, from_radius, _]) = (self.geometry, self.focal);
                x == from_x && y == from_y && from_radius == 0.0
            }
        };
        is_spread && self.tile_mode != TileMode::Decal
    }
}

/// `shader`'s geometry over `bounds`; `None` for a shader that is no gradient.
pub(in crate::record::batches) fn packed_geometry(
    shader: &Shader,
    bounds: Rect<f64>,
) -> Result<Option<PackedGeometry>, GeometryError> {
    gradient_rule(shader)?;
    let packed = match shader {
        Shader::LinearGradient {
            from,
            to,
            tile_mode,
            ..
        } => {
            packed_size(bounds)?;
            PackedGeometry {
                kind: GradientKind::Linear,
                tile_mode: *tile_mode,
                geometry: packed_linear_parameter([from.dx, from.dy], [to.dx, to.dy], bounds)?,
                focal: [0.0; 4],
            }
        }
        Shader::RadialGradient {
            center,
            radius,
            focal,
            focal_radius,
            tile_mode,
            ..
        } => {
            packed_size(bounds)?;
            let circles = packed_radial(
                (*center, *radius),
                (focal.unwrap_or(*center), focal_radius.unwrap_or(0.0)),
                bounds,
            )?;
            PackedGeometry {
                kind: GradientKind::Radial,
                tile_mode: *tile_mode,
                geometry: circles.second,
                focal: circles.first,
            }
        }
        Shader::SweepGradient {
            center,
            start_angle,
            end_angle,
            tile_mode,
            ..
        } => {
            packed_size(bounds)?;
            let x = packs_to_f32(center.dx - bounds.left())?;
            let y = packs_to_f32(center.dy - bounds.top())?;
            let [start, end] = packed_sweep_angles(*start_angle, *end_angle)?;
            PackedGeometry {
                kind: GradientKind::Sweep,
                tile_mode: *tile_mode,
                geometry: [x, y, start, end],
                focal: [0.0; 4],
            }
        }
        // Its instance holds the box all the same.
        Shader::Solid { .. } => {
            packed_size(bounds)?;
            return Ok(None);
        }
        _ => return Ok(None),
    };
    Ok(Some(packed))
}

fn packed_size(bounds: Rect<f64>) -> Result<(), GeometryError> {
    packs_to_f32(bounds.width())?;
    packs_to_f32(bounds.height())?;
    Ok(())
}
