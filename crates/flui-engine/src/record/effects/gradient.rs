//! Linear / radial / sweep gradient descriptors and their shared color stop.

use bytemuck::{Pod, Zeroable};
use flui_painting::paint::TileMode;
use flui_painting::styling::{Color, ColorRamp};

use crate::record::ramps::StopEncoding;

// =============================================================================
// Gradient Types
// =============================================================================

/// A single color stop in a gradient.
///
/// Gradients are defined by a series of stops, each with a color and position.
/// Colors are linearly interpolated between stops, as the ramp they are of encodes them.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct GradientStop {
    /// The colour as its ramp encodes it ([`ColorRamp::encoded`]), whose colour channels may lie
    /// outside `0.0..=1.0` (ADR-0470 §1); alpha in `0.0..=1.0`.
    color: [f32; 4],
    /// Position along the gradient, clamped to `0.0..=1.0` at construction.
    position: f32,
    /// The colour in straight sRGB: a mix of two stops is clipped to the range they and
    /// `0.0..=1.0` span together, as [`Color::lerp`] clips one.
    srgb: [f32; 3],
}

impl GradientStop {
    /// The stop of `ramp` in `color` at `position`, which is clamped to `0.0..=1.0`.
    #[must_use]
    pub(crate) fn of_ramp(ramp: &ColorRamp, color: Color, position: f32) -> Self {
        let [red, green, blue, _] = color.to_rgba_f32_array();
        Self {
            color: ramp.encoded(color),
            position: position.clamp(0.0, 1.0),
            srgb: [red, green, blue],
        }
    }

    /// Two points of a ramp in straight sRGB, which stand in the table where a stop would.
    #[must_use]
    pub(crate) fn of_points(points: [[f32; 4]; 2]) -> Self {
        bytemuck::cast(points)
    }

    /// Scales the alpha of the two points of [`Self::of_points`] by `opacity`.
    pub(crate) fn fade_points(&mut self, opacity: f32) {
        let points: &mut [[f32; 4]; 2] = bytemuck::cast_mut(self);
        for [_, _, _, alpha] in points {
            *alpha *= opacity;
        }
    }
}

/// The first bit of the flags word that holds the mode of a weighted draw:
/// `GRADIENT_MODE_SHIFT` of `include/coverage.wgsl`.
pub(crate) const GRADIENT_MODE_SHIFT: u32 = 8;

/// The bits of a gradient's flags word that tell a weighted pipeline the
/// draw's mode (ADR-0527 §2); none for a mode one blend source draws.
#[must_use]
pub(crate) fn weighted_mode_flags(blend: flui_painting::paint::BlendMode) -> u32 {
    crate::shaders::keys::weighted_mode_number(blend) << GRADIENT_MODE_SHIFT
}

/// Pack `TileMode` (bits `0..2`) and how the stops are encoded (bits `2..5`) into
/// `@location(5).w`.
#[must_use]
#[inline]
pub(crate) const fn pack_gradient_flags(tile_mode: TileMode, encoding: StopEncoding) -> u32 {
    let tile_bits = match tile_mode {
        TileMode::Clamp => 0,
        TileMode::Repeat => 1,
        TileMode::Mirror => 2,
        TileMode::Decal => 3,
    };
    tile_bits | (encoding.bits() << 2)
}

/// What an instance of every kind of gradient carries beside the geometry of its kind.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GradientShape {
    /// The box, whose top-left is `origin` in the draw's own coordinates.
    pub size: [f32; 2],
    pub origin: [f64; 2],
    /// Local to device; the instance holds it with `origin` folded in, so its box starts at zero
    /// and a large origin costs the box no precision.
    pub matrix: glam::DMat4,
    /// Horizontal corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii: [f32; 4],
    /// Vertical corner radii in the same order.
    pub corner_radii_y: [f32; 4],
    /// How many stops it has, or points where its flags say so.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// [`pack_gradient_flags`] and [`weighted_mode_flags`].
    pub flags: u32,
}

impl GradientShape {
    fn bounds(&self) -> [f32; 4] {
        let [width, height] = self.size;
        [0.0, 0.0, width, height]
    }

    fn transform(&self) -> [f32; 4] {
        let (across, down) = (self.matrix.x_axis, self.matrix.y_axis);
        [across.x, across.y, down.x, down.y].map(|coefficient| coefficient as f32)
    }

    fn translation(&self) -> [f32; 4] {
        let [x, y] = self.origin;
        let mapped = self.matrix * glam::dvec4(x, y, 0.0, 1.0);
        [mapped.x as f32, mapped.y as f32, 0.0, 0.0]
    }
}

fn device_corners(
    [x, y, w, h]: [f32; 4],
    transform: [f32; 4],
    translation: [f32; 4],
) -> [[f32; 2]; 4] {
    [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| {
        [
            transform[0] * p[0] + transform[2] * p[1] + translation[0],
            transform[1] * p[0] + transform[3] * p[1] + translation[1],
        ]
    })
}

/// Linear gradient instance data for GPU instancing (112 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct LinearGradientInstance {
    /// Rectangle bounds `[x, y, width, height]`.
    pub bounds: [f32; 4],
    /// Local parameter coefficients `[a, b, c, 0]`: `t = a*x + b*y + c`.
    pub linear_parameter: [f32; 4],
    /// Horizontal corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii: [f32; 4],
    /// How many stops it has, or points where its flags say so.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// Packed `tile_mode | (encoding << 2) | (weighted_mode << 8)` flags in
    /// `@location(5).w`: [`pack_gradient_flags`] and [`weighted_mode_flags`].
    pub flags: u32,
    /// Local-to-device affine columns.
    pub transform: [f32; 4],
    /// Local-to-device translation and Early-Z depth `[tx, ty, z, 0]`.
    pub transform_translate: [f32; 4],
    /// Vertical corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii_y: [f32; 4],
}

static_assertions::const_assert_eq!(std::mem::size_of::<LinearGradientInstance>(), 112);

impl LinearGradientInstance {
    /// The instance of `shape` whose parameter has the coefficients `linear_parameter`.
    pub(crate) fn new(shape: &GradientShape, linear_parameter: [f32; 4]) -> Self {
        Self {
            bounds: shape.bounds(),
            linear_parameter,
            corner_radii: shape.corner_radii,
            stop_count: shape.stop_count,
            stop_offset: shape.stop_offset,
            clip_id: shape.clip_id,
            flags: shape.flags,
            transform: shape.transform(),
            transform_translate: shape.translation(),
            corner_radii_y: shape.corner_radii_y,
        }
    }

    /// Moves it to where its stops stand in another table.
    #[must_use]
    pub(crate) const fn with_stop_offset(mut self, offset: u32) -> Self {
        self.stop_offset = offset;
        self
    }

    /// Gives it a slot of another segment's clip table (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// The corners of its box in device pixels.
    pub(crate) fn device_corners(&self) -> [[f32; 2]; 4] {
        device_corners(self.bounds, self.transform, self.transform_translate)
    }
}

/// Radial gradient instance data for GPU instancing (128 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct RadialGradientInstance {
    /// Rectangle bounds `[x, y, width, height]`.
    pub bounds: [f32; 4],
    /// Second circle center in normalized bounds-local coordinates.
    pub center: [f32; 2],
    /// Normalized second circle radius.
    pub radius: f32,
    /// GPU alignment padding, always zero.
    pub(crate) padding: f32,
    /// Horizontal corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii: [f32; 4],
    /// How many stops it has, or points where its flags say so.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// Packed `tile_mode | (encoding << 2) | (weighted_mode << 8)` flags in
    /// `@location(5).w`: [`pack_gradient_flags`] and [`weighted_mode_flags`].
    pub flags: u32,
    /// Local-to-device affine columns.
    pub transform: [f32; 4],
    /// Local-to-device translation, padded for the vertex attribute.
    pub transform_translate: [f32; 4],
    /// Normalized focal center, initial radius and inverse coordinate scale.
    pub focal: [f32; 4],
    /// Vertical corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii_y: [f32; 4],
}

static_assertions::const_assert_eq!(std::mem::size_of::<RadialGradientInstance>(), 128);

impl RadialGradientInstance {
    /// The instance of `shape` between the circle `focal` and the one of centre and radius given.
    pub(crate) fn new(shape: &GradientShape, [x, y, radius, _]: [f32; 4], focal: [f32; 4]) -> Self {
        Self {
            bounds: shape.bounds(),
            center: [x, y],
            radius,
            padding: 0.0,
            focal,
            corner_radii: shape.corner_radii,
            stop_count: shape.stop_count,
            stop_offset: shape.stop_offset,
            clip_id: shape.clip_id,
            flags: shape.flags,
            transform: shape.transform(),
            transform_translate: shape.translation(),
            corner_radii_y: shape.corner_radii_y,
        }
    }

    /// Moves it to where its stops stand in another table.
    #[must_use]
    pub(crate) const fn with_stop_offset(mut self, offset: u32) -> Self {
        self.stop_offset = offset;
        self
    }

    /// Gives it a slot of another segment's clip table (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// The corners of its box in device pixels.
    pub(crate) fn device_corners(&self) -> [[f32; 2]; 4] {
        device_corners(self.bounds, self.transform, self.transform_translate)
    }
}

/// Sweep (angular/conic) gradient instance data for GPU instancing (112 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct SweepGradientInstance {
    /// Rectangle bounds `[x, y, width, height]`.
    pub bounds: [f32; 4],
    /// Gradient center point (local coordinates).
    pub center: [f32; 2],
    /// Start and end angles in radians `[start_angle, end_angle]`.
    pub angles: [f32; 2],
    /// Horizontal corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii: [f32; 4],
    /// How many stops it has, or points where its flags say so.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// Packed `tile_mode | (encoding << 2) | (weighted_mode << 8)` flags in
    /// `@location(5).w`: [`pack_gradient_flags`] and [`weighted_mode_flags`].
    pub flags: u32,
    /// Local-to-device affine columns.
    pub transform: [f32; 4],
    /// Local-to-device translation, padded for the vertex attribute.
    pub transform_translate: [f32; 4],
    /// Vertical corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii_y: [f32; 4],
}

static_assertions::const_assert_eq!(std::mem::size_of::<SweepGradientInstance>(), 112);

impl SweepGradientInstance {
    /// The instance of `shape` around a centre, from an angle to another.
    pub(crate) fn new(shape: &GradientShape, [x, y, start, end]: [f32; 4]) -> Self {
        Self {
            bounds: shape.bounds(),
            center: [x, y],
            angles: [start, end],
            corner_radii: shape.corner_radii,
            stop_count: shape.stop_count,
            stop_offset: shape.stop_offset,
            clip_id: shape.clip_id,
            flags: shape.flags,
            transform: shape.transform(),
            transform_translate: shape.translation(),
            corner_radii_y: shape.corner_radii_y,
        }
    }

    /// Moves it to where its stops stand in another table.
    #[must_use]
    pub(crate) const fn with_stop_offset(mut self, offset: u32) -> Self {
        self.stop_offset = offset;
        self
    }

    /// Gives it a slot of another segment's clip table (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// The corners of its box in device pixels.
    pub(crate) fn device_corners(&self) -> [[f32; 2]; 4] {
        device_corners(self.bounds, self.transform, self.transform_translate)
    }
}
