//! Linear / radial / sweep gradient descriptors and their shared color stop.

use bytemuck::{Pod, Zeroable};
use flui_painting::styling::Color;
use glam::Vec2;

// =============================================================================
// Gradient Types
// =============================================================================

/// A single color stop in a gradient.
///
/// Gradients are defined by a series of stops, each with a color and position.
/// Colors are linearly interpolated between stops.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct GradientStop {
    /// RGBA color, straight (not premultiplied): extended-range sRGB encoding, whose
    /// colour channels may lie outside `0.0..=1.0` (ADR-0470 §1), alpha in `0.0..=1.0`.
    color: [f32; 4],
    /// Position along the gradient, clamped to `0.0..=1.0` at construction.
    position: f32,
    /// GPU alignment padding, always zero.
    padding: [f32; 3],
}

impl GradientStop {
    /// Create a new gradient stop in straight sRGB. `position` is clamped to `0.0..=1.0`.
    #[must_use]
    pub(crate) fn new(color: Color, position: f32) -> Self {
        Self::from_rgba(color.to_rgba_f32_array(), position)
    }

    /// Create a new gradient stop encoded for `color_space`.
    #[must_use]
    pub(crate) fn new_in_space(
        color: Color,
        position: f32,
        color_space: flui_painting::paint::GradientColorSpace,
    ) -> Self {
        use flui_painting::paint::GradientColorSpace;
        let [red, green, blue, alpha] = color.to_rgba_f32_array();
        match color_space {
            GradientColorSpace::Srgb => Self::from_rgba([red, green, blue, alpha], position),
            GradientColorSpace::LinearSrgb => {
                let rl = flui_painting::styling::srgb_to_linear(red);
                let gl = flui_painting::styling::srgb_to_linear(green);
                let bl = flui_painting::styling::srgb_to_linear(blue);
                Self::from_rgba([rl * alpha, gl * alpha, bl * alpha, alpha], position)
            }
            GradientColorSpace::Oklab => {
                let rl = flui_painting::styling::srgb_to_linear(red);
                let gl = flui_painting::styling::srgb_to_linear(green);
                let bl = flui_painting::styling::srgb_to_linear(blue);
                let lms_l = (0.412_221_46 * rl + 0.536_332_55 * gl + 0.051_445_995 * bl).cbrt();
                let lms_m = (0.211_903_5 * rl + 0.680_699_5 * gl + 0.107_396_96 * bl).cbrt();
                let lms_s = (0.088_302_46 * rl + 0.281_718_85 * gl + 0.629_978_7 * bl).cbrt();
                let ok_l = 0.210_454_26 * lms_l + 0.793_617_8 * lms_m - 0.004_072_047 * lms_s;
                let ok_a = 1.977_998_5 * lms_l - 2.428_592_2 * lms_m + 0.450_593_7 * lms_s;
                let ok_b = 0.025_904_037 * lms_l + 0.782_771_77 * lms_m - 0.808_675_77 * lms_s;
                Self::from_rgba([ok_l * alpha, ok_a * alpha, ok_b * alpha, alpha], position)
            }
        }
    }

    /// Create a stop from straight RGBA channels, extended-range colour channels and
    /// alpha in `0.0..=1.0`.
    #[must_use]
    pub(crate) fn from_rgba(rgba: [f32; 4], position: f32) -> Self {
        Self {
            color: rgba,
            position: position.clamp(0.0, 1.0),
            padding: [0.0; 3],
        }
    }
}

/// The first bit of the flags word that holds the draw's folded mode:
/// `GRADIENT_FOLDED_MODE_SHIFT` of `include/coverage.wgsl`.
pub(crate) const GRADIENT_FOLDED_MODE_SHIFT: u32 = 8;

/// The bits of a gradient's flags word that tell a folded pipeline the
/// draw's mode (ADR-0456 §2); none for a mode that does not fold.
#[must_use]
pub(crate) fn folded_mode_flags(blend: flui_painting::paint::BlendMode) -> u32 {
    crate::shaders::keys::folded_mode_number(blend) << GRADIENT_FOLDED_MODE_SHIFT
}

/// Pack `TileMode` (`bits 0..2`) and `GradientColorSpace` (`bits 2..4`) into `@location(5).w`.
#[must_use]
#[inline]
pub(crate) const fn pack_gradient_flags(
    tile_mode: flui_painting::paint::TileMode,
    color_space: flui_painting::paint::GradientColorSpace,
) -> u32 {
    use flui_painting::paint::{GradientColorSpace, TileMode};
    let tile_bits = match tile_mode {
        TileMode::Clamp => 0,
        TileMode::Repeat => 1,
        TileMode::Mirror => 2,
        TileMode::Decal => 3,
    };
    let space_bits = match color_space {
        GradientColorSpace::Srgb => 0,
        GradientColorSpace::LinearSrgb => 1,
        GradientColorSpace::Oklab => 2,
    };
    tile_bits | (space_bits << 2)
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
    /// Number of validated gradient stops.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// Packed `tile_mode | (color_space << 2) | (folded_mode << 8)` flags in
    /// `@location(5).w`: [`pack_gradient_flags`] and [`folded_mode_flags`].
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
    /// Create a new linear gradient instance.
    pub(crate) fn new(
        bounds: [f32; 4],
        linear_parameter: [f32; 4],
        corner_radii: [f32; 4],
        stop_count: u32,
    ) -> Self {
        Self {
            bounds,
            linear_parameter,
            corner_radii,
            stop_count,
            stop_offset: 0,
            clip_id: 0,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 4],
            corner_radii_y: corner_radii,
        }
    }

    /// Set the vertical semi-axes for elliptical corners.
    #[must_use]
    #[inline]
    pub(crate) const fn with_corner_radii_y(mut self, corner_radii_y: [f32; 4]) -> Self {
        self.corner_radii_y = corner_radii_y;
        self
    }

    pub(crate) fn with_transform(mut self, matrix: glam::DMat4, origin: [f64; 2]) -> Self {
        let mapped = matrix * glam::dvec4(origin[0], origin[1], 0.0, 1.0);
        self.bounds[0] = 0.0;
        self.bounds[1] = 0.0;
        self.transform = [
            matrix.x_axis.x as f32,
            matrix.x_axis.y as f32,
            matrix.y_axis.x as f32,
            matrix.y_axis.y as f32,
        ];
        self.transform_translate = [mapped.x as f32, mapped.y as f32, 0.0, 0.0];
        self
    }

    pub(crate) fn device_corners(&self) -> [[f32; 2]; 4] {
        let [x, y, w, h] = self.bounds;
        [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| {
            [
                self.transform[0] * p[0] + self.transform[2] * p[1] + self.transform_translate[0],
                self.transform[1] * p[0] + self.transform[3] * p[1] + self.transform_translate[1],
            ]
        })
    }

    /// Set the offset into the shared gradient stops buffer.
    pub(crate) fn with_stop_offset(mut self, offset: u32) -> Self {
        self.stop_offset = offset;
        self
    }

    /// Attach a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Attach packed `tile_mode | (color_space << 2) | (folded_mode << 8)`
    /// flags in `stops_and_clip.w`.
    #[must_use]
    #[inline]
    pub(crate) const fn with_flags(mut self, flags: u32) -> Self {
        self.flags = flags;
        self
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
    /// Number of validated gradient stops.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// Packed `tile_mode | (color_space << 2) | (folded_mode << 8)` flags in
    /// `@location(5).w`: [`pack_gradient_flags`] and [`folded_mode_flags`].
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
    /// Create a new radial gradient instance.
    pub(crate) fn new(
        bounds: [f32; 4],
        center: Vec2,
        radius: f32,
        corner_radii: [f32; 4],
        stop_count: u32,
    ) -> Self {
        Self {
            bounds,
            center: [center.x, center.y],
            radius,
            padding: 0.0,
            corner_radii,
            stop_count,
            stop_offset: 0,
            clip_id: 0,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 4],
            focal: [center.x, center.y, 0.0, 1.0],
            corner_radii_y: corner_radii,
        }
    }

    /// Set the vertical semi-axes for elliptical corners.
    #[must_use]
    #[inline]
    pub(crate) const fn with_corner_radii_y(mut self, corner_radii_y: [f32; 4]) -> Self {
        self.corner_radii_y = corner_radii_y;
        self
    }

    /// Set the normalized focal centre, initial radius and inverse coordinate scale.
    #[must_use]
    pub(crate) const fn with_focal(mut self, focal: [f32; 4]) -> Self {
        self.focal = focal;
        self
    }

    pub(crate) fn with_transform(mut self, matrix: glam::DMat4, origin: [f64; 2]) -> Self {
        let mapped = matrix * glam::dvec4(origin[0], origin[1], 0.0, 1.0);
        self.bounds[0] = 0.0;
        self.bounds[1] = 0.0;
        self.transform = [
            matrix.x_axis.x as f32,
            matrix.x_axis.y as f32,
            matrix.y_axis.x as f32,
            matrix.y_axis.y as f32,
        ];
        self.transform_translate = [mapped.x as f32, mapped.y as f32, 0.0, 0.0];
        self
    }

    pub(crate) fn device_corners(&self) -> [[f32; 2]; 4] {
        let [x, y, w, h] = self.bounds;
        [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| {
            [
                self.transform[0] * p[0] + self.transform[2] * p[1] + self.transform_translate[0],
                self.transform[1] * p[0] + self.transform[3] * p[1] + self.transform_translate[1],
            ]
        })
    }

    /// Set the offset into the shared gradient stops buffer.
    pub(crate) fn with_stop_offset(mut self, offset: u32) -> Self {
        self.stop_offset = offset;
        self
    }

    /// Attach a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Attach packed `tile_mode | (color_space << 2) | (folded_mode << 8)`
    /// flags in `stops_and_clip.w`.
    #[must_use]
    #[inline]
    pub(crate) const fn with_flags(mut self, flags: u32) -> Self {
        self.flags = flags;
        self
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
    /// Number of validated gradient stops.
    pub stop_count: u32,
    /// Offset into the shared gradient stops buffer.
    pub stop_offset: u32,
    /// Index into `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
    /// Packed `tile_mode | (color_space << 2) | (folded_mode << 8)` flags in
    /// `@location(5).w`: [`pack_gradient_flags`] and [`folded_mode_flags`].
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
    /// Create a new sweep gradient instance.
    pub(crate) fn new(
        bounds: [f32; 4],
        center: Vec2,
        start_angle: f32,
        end_angle: f32,
        corner_radii: [f32; 4],
        stop_count: u32,
    ) -> Self {
        Self {
            bounds,
            center: [center.x, center.y],
            angles: [start_angle, end_angle],
            corner_radii,
            stop_count,
            stop_offset: 0,
            clip_id: 0,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 4],
            corner_radii_y: corner_radii,
        }
    }

    /// Set the vertical semi-axes for elliptical corners.
    #[must_use]
    #[inline]
    pub(crate) const fn with_corner_radii_y(mut self, corner_radii_y: [f32; 4]) -> Self {
        self.corner_radii_y = corner_radii_y;
        self
    }

    pub(crate) fn with_transform(mut self, matrix: glam::DMat4, origin: [f64; 2]) -> Self {
        let mapped = matrix * glam::dvec4(origin[0], origin[1], 0.0, 1.0);
        self.bounds[0] = 0.0;
        self.bounds[1] = 0.0;
        self.transform = [
            matrix.x_axis.x as f32,
            matrix.x_axis.y as f32,
            matrix.y_axis.x as f32,
            matrix.y_axis.y as f32,
        ];
        self.transform_translate = [mapped.x as f32, mapped.y as f32, 0.0, 0.0];
        self
    }

    pub(crate) fn device_corners(&self) -> [[f32; 2]; 4] {
        let [x, y, w, h] = self.bounds;
        [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| {
            [
                self.transform[0] * p[0] + self.transform[2] * p[1] + self.transform_translate[0],
                self.transform[1] * p[0] + self.transform[3] * p[1] + self.transform_translate[1],
            ]
        })
    }

    /// Set the offset into the shared gradient stops buffer.
    pub(crate) fn with_stop_offset(mut self, offset: u32) -> Self {
        self.stop_offset = offset;
        self
    }

    /// Attach a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Attach packed `tile_mode | (color_space << 2) | (folded_mode << 8)`
    /// flags in `stops_and_clip.w`.
    #[must_use]
    #[inline]
    pub(crate) const fn with_flags(mut self, flags: u32) -> Self {
        self.flags = flags;
        self
    }
}
