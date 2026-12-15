//! Per-instance GPU data for the instanced pipelines: `RectInstance`,
//! `EllipticalRectInstance`, `CircleInstance`, `ArcInstance`,
//! `TextureInstance` and `GlyphInstance`, and
//! `InstanceBatch<T>`, the growable run of one kind that a segment holds.
//!
//! Each primitive kind draws N instances of one shared unit quad in a single
//! `draw_indexed(6 indices, N instances)`; an instance carries the shape's
//! local bounds, colour, radii and the 2×3 affine that maps it to device
//! space. Every instance type is `repr(C)` and `Pod`, so a batch uploads as
//! bytes, and each exposes the `wgpu::VertexBufferLayout` its pipeline is
//! built with.

use crate::record::state_stack::{Fitted, NotSnapped};
use bytemuck::{Pod, Zeroable};
use flui_foundation::geometry::{Point, Rect};
use flui_painting::styling::Color;

/// Instance data for a rectangle
///
/// This is uploaded to GPU as an instance buffer. Each rectangle gets one
/// instance. The GPU shader reads this data per-instance and transforms a
/// shared quad via a full 2×3 affine.
///
/// ## Affine representation
///
/// The vertex shader applies `device = M * local + t` where:
/// - `M` is the 2×2 linear part stored column-major in `transform`:
///   `[a, b, c, d]` → `mat2x2(a, b, c, d)` (x_col=(a,b), y_col=(c,d)).
/// - `t` is the translation stored in `transform_translate.xy`.
/// - `local` is the vertex position in local shape space (derived from
///   `bounds` which holds `[x_local, y_local, width_local, height_local]`).
///
/// For the baked-AABB fast path (axis-aligned SrcOver rect/rrect), `M` is
/// the identity matrix and `t` is zero, so `device = local + 0 = local` —
/// byte-identical to the pre-affine instanced output.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct RectInstance {
    /// Local-space bounding box `[x, y, width, height]`.
    pub bounds: [f32; 4],

    /// Color `[r, g, b, a]` in linear 0-1 range.
    pub color: [f32; 4],

    /// Corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    pub corner_radii: [f32; 4],

    /// 2x2 linear part of the affine transform, column-major:
    /// `[a, b, c, d]` -> x-column `(a, b)`, y-column `(c, d)`.
    /// Identity: `[1, 0, 0, 1]`.
    pub transform: [f32; 4],

    /// Translation part of the affine transform: `[tx, ty]`.
    pub transform_translate: [f32; 2],

    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,

    /// Packed shape and edge flags (`RECT_FLAG_ALIASED | RECT_FLAG_SUPERELLIPSE`).
    pub shape_flags: u32,

    /// Width of the concentric band in the instance's local units: `0.0`
    /// fills the shape, a positive `w` covers `-w <= d <= 0` of its rounded
    /// box distance `d`, the ring between the shape and the shape deflated by
    /// `w` (ADR-0427 §1).
    pub stroke_width: f32,
}

/// Bit 0 of [`RectInstance::shape_flags`]: hard shape edge (`Paint::anti_alias == false`).
pub(crate) const RECT_FLAG_ALIASED: u32 = 1;

/// Bit 1 of [`RectInstance::shape_flags`]: `n = 4` rounded-superellipse SDF (`RSuperellipse`).
pub(crate) const RECT_FLAG_SUPERELLIPSE: u32 = 2;

const _: () = assert!(std::mem::size_of::<RectInstance>() == 84);

/// Whether a box and its four corner radii qualify for the direct circular-corner
/// instanced SDF route (`sdRoundedBox` / `sdRoundedSuperellipse`).
///
/// Both SDFs select the active corner by the box midpoint (`p.x > 0`, `p.y > 0`) and
/// carry one scalar radius per corner, so every corner must be circular (`x == y`),
/// non-negative, finite, and at most half the shorter side (`<= min(w, h) * 0.5`).
#[inline]
pub(crate) fn is_direct_circular_box(
    bounds: Rect<f64>,
    radii: [flui_foundation::geometry::Radius<f64>; 4],
) -> bool {
    let fits = bounds.width().min(bounds.height()) * 0.5;
    bounds.is_finite()
        && bounds.width() > 0.0
        && bounds.height() > 0.0
        && radii.into_iter().all(|radius| {
            radius.x == radius.y && radius.x.is_finite() && radius.x >= 0.0 && radius.x <= fits
        })
}

impl RectInstance {
    /// A rectangle on the device grid (baked-AABB fast path): its fitted
    /// device rectangle under an identity linear part (ADR-0425 §4).
    #[must_use]
    pub(crate) fn rect(fitted: &Fitted, color: Color) -> Self {
        let rect = fitted.device();
        Self {
            bounds: [
                (rect.left() as f32),
                (rect.top() as f32),
                (rect.width() as f32),
                (rect.height() as f32),
            ],
            color: color.to_rgba_f32_array(),
            corner_radii: [0.0; 4],
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 2],
            clip_id: 0,
            shape_flags: 0,
            stroke_width: 0.0,
        }
    }

    /// Marks this instance's own edge as hard, skipping the SDF's
    /// anti-aliasing (`Paint::anti_alias == false`).
    #[must_use]
    pub(crate) const fn aliased(mut self) -> Self {
        self.shape_flags |= RECT_FLAG_ALIASED;
        self
    }

    /// Evaluates the `n = 4` rounded-superellipse SDF instead of the circular-arc rounded box.
    #[must_use]
    pub(crate) const fn superellipse(mut self) -> Self {
        self.shape_flags |= RECT_FLAG_SUPERELLIPSE;
        self
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Draws the concentric band of `width` local units inside the shape
    /// instead of filling it (ADR-0427 §1).
    #[must_use]
    pub(crate) const fn band(mut self, width: f32) -> Self {
        self.stroke_width = width;
        self
    }

    /// A rounded rectangle whose bounds are on the device grid, with
    /// per-corner radii in the local units of `scale`, the device scale of
    /// each axis, clamped to the fitted size (ADR-0425 §4). Under one scale on
    /// both axes the bounds and radii are baked in device pixels; under two,
    /// the instance keeps local bounds under a diagonal linear part, so an
    /// elliptical corner stays elliptical.
    #[must_use]
    pub(crate) fn rounded_rect_corners(
        fitted: &Fitted,
        scale: [f64; 2],
        color: Color,
        radii: [f32; 4],
    ) -> Self {
        let placement = FittedPlacement::new(fitted, scale);
        let bounds = placement.bounds;
        let half = bounds[2].min(bounds[3]) * 0.5;
        Self {
            bounds,
            color: color.to_rgba_f32_array(),
            corner_radii: radii.map(|radius| (radius * placement.radius_scale).min(half)),
            transform: placement.transform,
            transform_translate: placement.translate,
            clip_id: 0,
            shape_flags: 0,
            stroke_width: 0.0,
        }
    }

    /// An instance for geometry that is not on the device grid, a rotated or
    /// skewed rect or rrect among it (affine path). `route` is why the draw
    /// is here rather than on the grid.
    #[must_use]
    pub(crate) fn with_affine_transform(
        local_bounds: [f32; 4],
        color: Color,
        corner_radii: [f32; 4],
        linear_cols: [f32; 4],
        translation: [f32; 2],
        route: NotSnapped,
    ) -> Self {
        let _ = route;
        Self {
            bounds: local_bounds,
            color: color.to_rgba_f32_array(),
            corner_radii,
            transform: linear_cols,
            transform_translate: translation,
            clip_id: 0,
            shape_flags: 0,
            stroke_width: 0.0,
        }
    }

    /// Get wgpu vertex buffer layout for instance data (84 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x2,
            7 => Uint32,
            8 => Uint32,
            9 => Float32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Where a rounded box whose bounds are on the device grid stands: under one
/// device scale on both axes its bounds and radii are baked in device pixels
/// under the identity, under two it keeps local bounds under a diagonal linear
/// part, so an elliptical corner stays elliptical (ADR-0425 §4).
struct FittedPlacement {
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
    /// From a recorded radius to the units of `bounds`.
    radius_scale: f32,
}

impl FittedPlacement {
    fn new(fitted: &Fitted, scale: [f64; 2]) -> Self {
        let device = fitted.device();
        if scale[0] == scale[1] {
            Self {
                bounds: [
                    device.left() as f32,
                    device.top() as f32,
                    device.width() as f32,
                    device.height() as f32,
                ],
                transform: [1.0, 0.0, 0.0, 1.0],
                translate: [0.0; 2],
                radius_scale: scale[0] as f32,
            }
        } else {
            Self {
                bounds: [
                    0.0,
                    0.0,
                    (device.width() / scale[0]) as f32,
                    (device.height() / scale[1]) as f32,
                ],
                transform: [scale[0] as f32, 0.0, 0.0, scale[1] as f32],
                translate: [device.left() as f32, device.top() as f32],
                radius_scale: 1.0,
            }
        }
    }
}

/// The corners of a rounded box the instanced SDFs draw, in its local units,
/// each `[top_left, top_right, bottom_right, bottom_left]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BoxCorners {
    /// Every corner circular and at most half the shorter side: one radius a
    /// corner, drawn by [`RectInstance`], whose `sdRoundedBox` picks the
    /// corner of a point by its quadrant.
    Circular([f32; 4]),
    /// Some corner elliptical or longer than half the shorter side: drawn by
    /// [`EllipticalRectInstance`], which reads every corner's radius box.
    Elliptical {
        /// The horizontal semi-axis of each corner.
        x: [f32; 4],
        /// The vertical semi-axis of each corner.
        y: [f32; 4],
    },
}

impl BoxCorners {
    /// The corners of the box `bounds` whose `radii` already fit it, as
    /// `RRect::normalized` leaves them. A corner zero on either axis is
    /// square, as `RRect::contains` reads it and `Path` draws it.
    #[must_use]
    pub(crate) fn of_normalized(
        bounds: Rect<f64>,
        radii: [flui_foundation::geometry::Radius<f64>; 4],
    ) -> Self {
        /// The relative slack within which a circular radius is half the
        /// shorter side: the rounding of `RRect::normalized`'s factor, which
        /// fits a pill's radii to exactly half its height.
        const HALF_SIDE_SLACK: f64 = 1e-9;
        let radii = radii.map(|radius| {
            if radius.x > 0.0 && radius.y > 0.0 {
                radius
            } else {
                flui_foundation::geometry::Radius::ZERO
            }
        });
        let half = bounds.width().min(bounds.height()) * 0.5;
        let circular = radii
            .into_iter()
            .all(|radius| radius.x == radius.y && radius.x <= half + half * HALF_SIDE_SLACK);
        if circular {
            Self::Circular(radii.map(|radius| radius.x as f32))
        } else {
            Self::Elliptical {
                x: radii.map(|radius| radius.x as f32),
                y: radii.map(|radius| radius.y as f32),
            }
        }
    }

    /// The corners of the box `bounds` whose `radii` a path draws as they
    /// are given: each finite and non-negative, a corner zero on one axis
    /// zero on both, and the two radii along each side no longer than it, so
    /// that fitting them changes nothing. `None` for any other box, whose
    /// curves only the path holds.
    #[must_use]
    pub(crate) fn of_unbuilt(
        bounds: Rect<f64>,
        radii: [flui_foundation::geometry::Radius<f64>; 4],
    ) -> Option<Self> {
        let [top_left, top_right, bottom_right, bottom_left] = radii;
        let (width, height) = (bounds.width(), bounds.height());
        let fits = bounds.is_finite()
            && width > 0.0
            && height > 0.0
            && radii.into_iter().all(|radius| {
                radius.x.is_finite()
                    && radius.y.is_finite()
                    && radius.x >= 0.0
                    && radius.y >= 0.0
                    && (radius.x > 0.0) == (radius.y > 0.0)
            })
            && top_left.x + top_right.x <= width
            && bottom_left.x + bottom_right.x <= width
            && top_left.y + bottom_left.y <= height
            && top_right.y + bottom_right.y <= height;
        fits.then(|| Self::of_normalized(bounds, radii))
    }
}

/// Instance data for a rounded box whose corners are ellipses: the light
/// variant beside [`RectInstance`] (ADR-0427 §1), so that a box with circular
/// corners keeps its 84 bytes and its one-radius field. `rect_elliptical.wgsl`
/// intersects the box with each corner's ellipse wherever a point lies in that
/// corner's radius box.
///
/// The placement is [`RectInstance`]'s: `bounds` in local units under the
/// affine `device = M * local + t`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct EllipticalRectInstance {
    /// Local-space bounding box `[x, y, width, height]`.
    pub bounds: [f32; 4],

    /// Color `[r, g, b, a]` in linear 0-1 range.
    pub color: [f32; 4],

    /// Horizontal semi-axis of each corner `[top_left, top_right, bottom_right, bottom_left]`,
    /// in the units of `bounds`.
    pub radii_x: [f32; 4],

    /// Vertical semi-axis of each corner, in the order and units of `radii_x`.
    pub radii_y: [f32; 4],

    /// 2x2 linear part of the affine transform, column-major `[a, b, c, d]`.
    pub transform: [f32; 4],

    /// Translation part of the affine transform: `[tx, ty]`.
    pub transform_translate: [f32; 2],

    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,

    /// [`RECT_FLAG_ALIASED`] or zero.
    pub shape_flags: u32,
}

const _: () = assert!(std::mem::size_of::<EllipticalRectInstance>() == 96);

impl EllipticalRectInstance {
    /// A box placed as `placed`, a [`RectInstance`] built for the same box
    /// with zero radii, its colour, clip and flags kept, whose corners are
    /// `x` and `y` in recorded units, which `radius_scale` takes to the units
    /// of its bounds. A radius longer than its side is cut to the side.
    #[must_use]
    pub(crate) fn placed_as(
        placed: &RectInstance,
        radius_scale: f32,
        x: [f32; 4],
        y: [f32; 4],
    ) -> Self {
        let [_, _, width, height] = placed.bounds;
        Self {
            bounds: placed.bounds,
            color: placed.color,
            radii_x: x.map(|radius| (radius * radius_scale).min(width)),
            radii_y: y.map(|radius| (radius * radius_scale).min(height)),
            transform: placed.transform,
            transform_translate: placed.transform_translate,
            clip_id: placed.clip_id,
            shape_flags: placed.shape_flags & RECT_FLAG_ALIASED,
        }
    }

    /// The scale [`Self::placed_as`] takes for a box placed on the grid at
    /// the device scale `scale` of each axis, as
    /// [`RectInstance::rounded_rect_corners`] places it.
    #[must_use]
    pub(crate) fn fitted_radius_scale(fitted: &Fitted, scale: [f64; 2]) -> f32 {
        FittedPlacement::new(fitted, scale).radius_scale
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Get wgpu vertex buffer layout for instance data (96 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x4,
            7 => Float32x2,
            8 => Uint32,
            9 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Instance data for a circle or ellipse rendered via the affine instanced SDF path.
///
/// ## Layout and affine design
///
/// Mirrors [`RectInstance`]: the vertex shader applies `device = M * local + t` where:
/// - `M` is the 2×2 linear part stored column-major in `transform`:
///   `[a, b, c, d]` → x-column `(a, b)`, y-column `(c, d)`.
/// - `t` is the translation stored in `transform_translate.xy`.
/// - `local` is `unit_pos * radius + [cx, cy]`, where `unit_pos ∈ [-1,1]²`
///   and `[cx, cy]` is the local-space center from `center_radius.xy`.
///
/// ## Baked fast path (axis-aligned SrcOver circles)
///
/// [`CircleInstance::new`] produces `transform = diag(sx, sy)`,
/// `transform_translate = [cx_dev, cy_dev, 0, 0]`, and `center_radius = [0, 0, r, 0]`.
/// The vertex shader computes `local = unit_pos * radius` (origin-centered) then
/// `device = diag(sx,sy)*local + center_dev`. The device center lives in the
/// translation so the scale never multiplies it — matching the pre-affine path,
/// which added `center` directly and scaled only `normalized_pos * radius`.
/// (Putting the center inside `local` would double-scale it under any non-unit
/// CTM scale, e.g. HiDPI DPR>1.)
///
/// ## Affine path (rotated circles, ellipses, ovals under a general transform)
///
/// [`CircleInstance::with_affine_transform`] uses `center_radius = [0,0,1,0]`
/// (unit circle at origin). `transform` encodes `M_world * diag(rx, ry)`:
///   - circle of radius `r` at center `c` under `M_w + t_w`:
///     `linear = [M_w.a*r, M_w.b*r, M_w.c*r, M_w.d*r]`,
///     `translate = M_w * c + t_w`.
///   - ellipse with semi-axes `(rx, ry)`:
///     `linear = [M_w.a*rx, M_w.b*rx, M_w.c*ry, M_w.d*ry]`.
///
/// The SDF fragment evaluates `length(unit_pos) - 1.0`, which is 0 at the unit-circle
/// edge; `fwidth` gives ~1-device-px AA at any radius, scale, or rotation.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct CircleInstance {
    /// Radius in `.z`; `.xy` is unused (the center lives in `transform_translate`).
    pub center_radius: [f32; 4],

    /// Color `[r, g, b, a]` in linear 0-1 range.
    pub color: [f32; 4],

    /// 2x2 linear part of the affine transform, column-major `[a, b, c, d]`.
    pub transform: [f32; 4],

    /// Translation part of the affine transform `[tx, ty]` (device center).
    pub transform_translate: [f32; 2],

    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,

    /// Explicit padding to 64-byte stride.
    pub _pad: u32,
}

impl CircleInstance {
    /// Create a circle instance (baked fast path).
    #[must_use]
    pub(crate) fn new(center: Point<f64>, radius: f32, color: Color, scale_xy: [f32; 2]) -> Self {
        Self {
            center_radius: [0.0, 0.0, radius, 0.0],
            color: color.to_rgba_f32_array(),
            transform: [scale_xy[0], 0.0, 0.0, scale_xy[1]],
            transform_translate: [(center.x as f32), (center.y as f32)],
            clip_id: 0,
            _pad: 0,
        }
    }

    /// Create a circle or ellipse instance for the full-affine SDF path.
    #[must_use]
    pub(crate) fn with_affine_transform(
        linear_cols: [f32; 4],
        color: Color,
        translation: [f32; 2],
    ) -> Self {
        Self {
            center_radius: [0.0, 0.0, 1.0, 0.0],
            color: color.to_rgba_f32_array(),
            transform: linear_cols,
            transform_translate: translation,
            clip_id: 0,
            _pad: 0,
        }
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Get wgpu vertex buffer layout for instance data (64 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x2,
            6 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Instance data for an arc (pie sector) rendered via the affine instanced SDF path.
///
/// ## Layout and affine design
///
/// Mirrors [`CircleInstance`]'s affine path: the vertex shader applies
/// `device = M * local + t` where:
/// - `M` is the 2×2 linear part stored column-major in `transform`:
///   `[a, b, c, d]` → x-column `(a, b)`, y-column `(c, d)`.
/// - `t` is the translation stored in `transform_translate.xy` — the device
///   **center**, added AFTER M so the linear part never scales it (the same
///   contract as circles).
/// - `local` is `unit_pos` (origin-centered unit disk; the radius is folded into M).
///
/// ## Single (affine) path
///
/// Every SrcOver filled arc — axis-aligned or rotated — routes through
/// [`ArcInstance::with_affine_transform`], which uses `center_radius = [0,0,1,0]`
/// (unit circle at origin, radius folded into `transform`). `transform` encodes
/// `M_world * r`:
///   `linear = [M_w.a*r, M_w.b*r, M_w.c*r, M_w.d*r]`,
///   `translate = M_w * center_local + t_w`.
/// The axis-aligned case is just `M_world = diag(sx, sy)`, so a separate baked
/// constructor is unnecessary.
///
/// The fragment evaluates `length(unit_pos) - 1.0` for radial AA and a
/// screen-space angular SDF for the sector edges; `fwidth` gives ~1-device-px AA
/// at any radius, scale, or rotation.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct ArcInstance {
    /// Always `[0, 0, 1, 0]`: unit circle at origin, radius folded into `transform`;
    /// `.xy` unused (the center lives in `transform_translate`).
    pub center_radius: [f32; 4],

    /// Angles in radians `[start_angle, sweep_angle, 0, 0]`.
    ///
    /// `start_angle`: where the arc begins (0 = +X right, π/2 = +Y down, π = left).
    /// `sweep_angle`: how much to sweep (positive = clockwise in screen Y-down space,
    /// negative = counter-clockwise). A sweep of ±2π or larger means a full circle.
    pub angles: [f32; 4],

    /// Color `[r, g, b, a]` in linear 0–1 range.
    pub color: [f32; 4],

    /// 2×2 linear part of the affine transform, column-major:
    /// `[a, b, c, d]` → x-column `(a, b)`, y-column `(c, d)`.
    /// Encodes `M_world * r` (radius folded in); axis-aligned is `diag(sx, sy) * r`.
    pub transform: [f32; 4],

    /// Translation `[tx, ty]` = the device center `M_w * center_local + t_w`.
    /// Added AFTER `M` in the shader, so the linear part never scales it.
    pub transform_translate: [f32; 2],

    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,

    /// Keeps the instance a whole number of 16-byte rows; always zero.
    pub padding: u32,
}

const _: () = assert!(std::mem::size_of::<ArcInstance>() == 80);

impl ArcInstance {
    /// Create an arc instance for the full-affine SDF path.
    ///
    /// Use this for any SrcOver arc that needs rotation or non-uniform scale
    /// (rotated arcs under a general world transform).
    ///
    /// The unit circle at origin is the canonical local shape: `center_radius =
    /// [0, 0, 1, 0]`. The vertex shader applies `device = M * unit_pos * 1 + t`
    /// and passes `unit_pos` to the fragment, which evaluates the radial and
    /// angular SDFs — correct for any affine (fwidth gives ~1-device-px AA).
    ///
    /// `linear_cols` encodes `M_world * r` column-major `[a, b, c, d]`:
    ///   `linear = [M_w.a*r, M_w.b*r, M_w.c*r, M_w.d*r]`
    ///
    /// `translation` is `[tx, ty]` = `M_w * center_local + t_w` in device pixels.
    #[must_use]
    pub(crate) fn with_affine_transform(
        linear_cols: [f32; 4],
        start_angle: f32,
        sweep_angle: f32,
        color: Color,
        translation: [f32; 2],
    ) -> Self {
        Self {
            // Unit circle at local origin; the affine encodes radius + world transform.
            center_radius: [0.0, 0.0, 1.0, 0.0],
            angles: [start_angle, sweep_angle, 0.0, 0.0],
            color: color.to_rgba_f32_array(),
            transform: linear_cols,
            transform_translate: translation,
            clip_id: 0,
            padding: 0,
        }
    }

    // `ArcInstance::ellipse(...)` was deleted (zero call sites).
    // Re-lands with a concrete consumer when needed. All SrcOver arcs now use
    // `with_affine_transform`; an elliptical arc folds `M_world * diag(rx, ry)`
    // into `linear_cols` (mirroring `oval`).

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Get wgpu vertex buffer layout for instance data; the padding word is
    /// not read.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            // Center + radius [0, 0, radius, _] (location 2)
            2 => Float32x4,
            // Angles [start, sweep, 0, 0] (location 3)
            3 => Float32x4,
            // Color [r, g, b, a] (location 4)
            4 => Float32x4,
            // 2×2 linear affine [a, b, c, d] column-major (location 5)
            5 => Float32x4,
            // Affine translation [tx, ty] (location 6) and clip slot (location 7)
            6 => Float32x2,
            7 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Instance data for a textured quad (images, sprites, icons)
///
/// Used for rendering images, icons, and sprites with GPU instancing.
/// Supports texture atlases via UV coordinates.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct TextureInstance {
    /// Device origin and horizontal basis `[ox, oy, xx, xy]`.
    pub origin_and_x: [f32; 4],

    /// Source UV coordinates `[u_min, v_min, u_max, v_max]` in `0.0..=1.0`.
    pub src_uv: [f32; 4],

    /// Color tint `[r, g, b, a]` in `0.0..=1.0`.
    pub tint: [f32; 4],

    /// Vertical basis `[yx, yy]` in device pixels.
    pub axis_y: [f32; 2],

    /// `[clip_id, source_mode]` where `clip_id` indexes `@group(2)` `clip_table`
    /// (`0` = unclipped) and `source_mode` is `0` (premultiplied/default), `1` (opaque),
    /// `2` (premultiply straight mip-0 texels before software bilinear filtering), or
    /// `3` (hardware trilinear/compressed straight-alpha texels premultiplied post-fetch).
    pub clip_and_mode: [u32; 2],

    /// Original decoded image region in texture UVs, independent of source crop.
    /// Bilinear taps clamp to this image's texels rather than atlas gutters.
    pub original_image_uv: [f32; 4],
}

static_assertions::const_assert_eq!(std::mem::size_of::<TextureInstance>(), 80);

impl TextureInstance {
    /// Attach a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_and_mode[0] = clip_id;
        self
    }

    /// Declare an opaque source whose sampled alpha channel is ignored.
    pub(crate) fn with_opaque_source(mut self) -> Self {
        self.clip_and_mode[1] = 1;
        self
    }

    #[must_use]
    #[inline]
    fn with_straight_source(mut self, mode: u32) -> Self {
        self.clip_and_mode[1] = mode;
        let alpha = self.tint[3];
        self.tint = [
            self.tint[0] * alpha,
            self.tint[1] * alpha,
            self.tint[2] * alpha,
            alpha,
        ];
        self
    }

    /// Bilinear straight sources interpolate premultiplied coverage, so the
    /// shader output and opacity tint must both use the premultiplied path.
    #[must_use]
    pub(crate) fn with_linear_straight_source(self) -> Self {
        self.with_straight_source(2)
    }

    /// Hardware-sampled straight-alpha sources (mipmapped `Rgba8Unorm` pyramids and
    /// block-compressed `KTX2` textures) sample via `textureSampleGrad` and convert
    /// straight RGBA to premultiplied RGBA through `filterSourceTexel`.
    #[must_use]
    pub(crate) fn with_hardware_straight_source(self) -> Self {
        self.with_straight_source(3)
    }

    pub(crate) fn filters_straight_as_premultiplied(&self) -> bool {
        matches!(self.clip_and_mode[1], 2 | 3)
    }

    /// Create a simple textured quad instance.
    #[must_use]
    pub(crate) fn new(dst_rect: flui_foundation::geometry::Rect<f64>, tint: Color) -> Self {
        Self {
            origin_and_x: [
                (dst_rect.left() as f32),
                (dst_rect.top() as f32),
                (dst_rect.width() as f32),
                0.0,
            ],
            src_uv: [0.0, 0.0, 1.0, 1.0],
            tint: tint.to_rgba_f32_array(),
            axis_y: [0.0, dst_rect.height() as f32],
            clip_and_mode: [0; 2],
            original_image_uv: [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// Create a textured quad with custom UV coordinates (for texture atlas).
    #[must_use]
    pub(crate) fn with_uv(
        dst_rect: flui_foundation::geometry::Rect<f64>,
        src_uv: [f32; 4],
        tint: Color,
    ) -> Self {
        Self {
            origin_and_x: [
                (dst_rect.left() as f32),
                (dst_rect.top() as f32),
                (dst_rect.width() as f32),
                0.0,
            ],
            src_uv,
            tint: tint.to_rgba_f32_array(),
            axis_y: [0.0, dst_rect.height() as f32],
            clip_and_mode: [0; 2],
            original_image_uv: [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// Create a textured quad with custom UV and a raw `[f32; 4]` tint.
    #[must_use]
    pub(crate) fn with_uv_tint_f32(
        dst_rect: flui_foundation::geometry::Rect<f64>,
        src_uv: [f32; 4],
        tint: [f32; 4],
    ) -> Self {
        Self {
            origin_and_x: [
                (dst_rect.left() as f32),
                (dst_rect.top() as f32),
                (dst_rect.width() as f32),
                0.0,
            ],
            src_uv,
            tint,
            axis_y: [0.0, dst_rect.height() as f32],
            clip_and_mode: [0; 2],
            original_image_uv: [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// Set a validated device-space affine quad while preserving UV and clip.
    pub(crate) fn with_quad(mut self, origin: [f32; 2], x: [f32; 2], y: [f32; 2]) -> Self {
        self.origin_and_x = [origin[0], origin[1], x[0], x[1]];
        self.axis_y = y;
        self
    }

    pub(crate) fn with_original_image_uv(mut self, bounds: [f32; 4]) -> Self {
        self.original_image_uv = bounds;
        self
    }

    pub(crate) fn corners(&self) -> [[f32; 2]; 4] {
        let [ox, oy, xx, xy] = self.origin_and_x;
        let [yx, yy] = self.axis_y;
        [
            [ox, oy],
            [ox + xx, oy + xy],
            [ox + xx + yx, oy + xy + yy],
            [ox + yx, oy + yy],
        ]
    }

    /// Get wgpu vertex buffer layout for instance data (80 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x2,
            6 => Uint32x2,
            7 => Float32x4,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// One rasterised glyph quad, sampled from the glyph atlas.
///
/// The atlas texel rectangle is carried in texels rather than normalised
/// UVs: the atlas may grow between this instance's recording and its draw,
/// and a texel position survives a grow (allocations keep their place)
/// where a normalised one would not. The shader divides by the atlas
/// dimensions it is bound with.
///
/// The quad is placed as `origin + transform × (rect.xy + corner × rect.zw)`:
/// under a uniform CTM `transform` is the identity, `origin` is zero and
/// `rect` is the device rectangle; under a rotated or anisotropic CTM `rect`
/// is in the paragraph's raster space and `transform` is the CTM's linear
/// part divided by the raster scale.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct GlyphInstance {
    /// Quad rectangle `[x, y, width, height]` in the space `transform` maps
    /// from.
    pub dst_rect: [f32; 4],
    /// Atlas texel origin `[u, v]`, page mode in lane 2 (`0` mask, `1` colour,
    /// `2` colour silhouette, `3` MSDF), and in lane 3 an MSDF glyph's edge
    /// bias: the texels its outline grows by on each side in the field's
    /// canonical size, `0.0` for every other page.
    pub atlas: [f32; 4],
    /// Straight-alpha colour `[r, g, b, a]`, opacity already folded into
    /// `a`. A colour-page glyph uses only `a`.
    pub color: [f32; 4],
    /// 2x2 linear part `[a, b, c, d]`, column-major, applied to `dst_rect`
    /// points; identity for the uniform-CTM path.
    pub transform: [f32; 4],
    /// Device-pixel translation `[tx, ty, z]` added after `transform`.
    pub origin: [f32; 3],
    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub clip_id: u32,
}

impl GlyphInstance {
    /// A glyph quad covering `dst_rect` in device pixels, sampled from the
    /// page named by `color_page` at texel `(u, v)`.
    #[must_use]
    #[inline]
    pub(crate) fn with_rgba(
        dst_rect: [f32; 4],
        atlas_texel: [u32; 2],
        color_page: bool,
        color: [f32; 4],
    ) -> Self {
        Self {
            dst_rect,
            atlas: [
                atlas_texel[0] as f32,
                atlas_texel[1] as f32,
                if color_page { 1.0 } else { 0.0 },
                0.0,
            ],
            color,
            transform: [1.0, 0.0, 0.0, 1.0],
            origin: [0.0; 3],
            clip_id: 0,
        }
    }

    /// A glyph quad sampled from an MSDF slot (`page = 3`) on the `Rgba8Unorm`
    /// atlas page, its outline grown by `edge_bias` canonical texels on each
    /// side: the synthetic bold the glyph's own size adds over what the slot's
    /// canonical size drew.
    #[must_use]
    #[inline]
    pub(crate) fn with_msdf(
        dst_rect: [f32; 4],
        atlas_texel: [u32; 2],
        edge_bias: f32,
        color: [f32; 4],
    ) -> Self {
        Self {
            dst_rect,
            atlas: [atlas_texel[0] as f32, atlas_texel[1] as f32, 3.0, edge_bias],
            color,
            transform: [1.0, 0.0, 0.0, 1.0],
            origin: [0.0; 3],
            clip_id: 0,
        }
    }

    /// The quad drawn as a silhouette (ADR-0309 §3): a colour-page glyph's
    /// coverage, its alpha, tinted by the instance colour (page kind `2`),
    /// as a text shadow inks an emoji. Mask (`0`) and MSDF (`3`) glyphs already
    /// tint by `color`.
    #[must_use]
    pub(crate) fn silhouette(mut self, is_color_bitmap: bool) -> Self {
        if is_color_bitmap {
            self.atlas[2] = 2.0;
        }
        self
    }

    /// Places the quad through `linear` (column-major `[a, b, c, d]`) and
    /// then `origin`, for a paragraph recorded under a non-uniform CTM.
    #[must_use]
    pub(crate) fn with_affine(mut self, linear: [f32; 4], origin: [f32; 2]) -> Self {
        self.transform = linear;
        self.origin = [origin[0], origin[1], 0.0];
        self
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Vertex buffer layout for instance data (80 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x3,
            7 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

// =============================================================================
// Gradient instances (defined in `record/effects/`, re-exported here)
// =============================================================================

/// Linear gradient instance data for GPU instancing (96 bytes).
pub(crate) use crate::record::effects::LinearGradientInstance;

impl LinearGradientInstance {
    /// Get wgpu vertex buffer layout for instance data.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // linear parameter
            4 => Float32x4, // corner radii
            5 => Uint32x4,  // [stop_count, stop_offset, clip_id, _pad]
            6 => Float32x4, // local-to-device linear part
            7 => Float32x4, // local-to-device translation
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Radial gradient instance data for GPU instancing (112 bytes).
pub(crate) use crate::record::effects::RadialGradientInstance;

impl RadialGradientInstance {
    /// Get wgpu vertex buffer layout for instance data.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // radial center, radius, tile mode
            4 => Float32x4, // corner radii
            5 => Uint32x4,  // [stop_count, stop_offset, clip_id, _pad]
            6 => Float32x4, // local-to-device linear part
            7 => Float32x4, // local-to-device translation
            8 => Float32x4, // focal centre, initial radius, inverse scale
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Sweep gradient instance data for GPU instancing (96 bytes).
pub(crate) use crate::record::effects::SweepGradientInstance;

impl SweepGradientInstance {
    /// Get wgpu vertex buffer layout for instance data.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // sweep center and angles
            4 => Float32x4, // corner radii
            5 => Uint32x4,  // [stop_count, stop_offset, clip_id, _pad]
            6 => Float32x4, // local-to-device linear part
            7 => Float32x4, // local-to-device translation
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

// =============================================================================
// Shadow Instances
// =============================================================================

/// Shadow instance data for GPU instancing
pub(crate) use crate::record::effects::ShadowInstance;

impl ShadowInstance {
    /// Get wgpu vertex buffer layout for instance data (128 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            // Expanded quad bounds in device pixels (location 2)
            2 => Float32x4,
            // Outer center (device) + local size (location 3)
            3 => Float32x4,
            // Column-major 2x2 inverse linear CTM (location 4)
            4 => Float32x4,
            // Local X corner radii [tl, tr, br, bl] (location 5)
            5 => Float32x4,
            // Local Y corner radii [tl, tr, br, bl] (location 6)
            6 => Float32x4,
            // Inner local size + device shadow offset (location 7)
            7 => Float32x4,
            // Device blur sigma + local spread (location 8)
            8 => Float32x2,
            // Shadow flags + padding (location 9)
            9 => Uint32x2,
            // Linear RGBA shadow color (location 10)
            10 => Float32x4,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Ultra-compact 36-byte axis-aligned opaque rectangle for Early-Z pass
/// (2.22× smaller than 80-byte `RectInstance`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactOpaqueRectInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) depth_z: f32,
}

impl CompactOpaqueRectInstance {
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// A scissor rectangle in attachment texels packed as four `u16`:
/// `[left | top << 16, right | bottom << 16]`, which a compact early-Z vertex
/// shader applies by clamping its quad (ADR-0427 §3). An attachment is at
/// most `u16::MAX` texels on a side, so every texel rectangle packs exactly.
#[must_use]
pub(crate) fn pack_texel_scissor(rect: Option<crate::pixel_space::TexelRect>) -> [u32; 2] {
    let Some(rect) = rect else {
        // No texel: an empty rectangle at the origin clamps the quad away.
        return [0, 0];
    };
    let clamp = |value: u32| value.min(u32::from(u16::MAX));
    let right = clamp(rect.x().saturating_add(rect.width()));
    let bottom = clamp(rect.y().saturating_add(rect.height()));
    [
        clamp(rect.x()) | (clamp(rect.y()) << 16),
        right | (bottom << 16),
    ]
}

/// Compact 68-byte axis-aligned antialiased rounded box or concentric band
/// for early-Z pass 2: its clip slot and scissor ride in the instance, so
/// runs under different clips share one draw (ADR-0427 §3).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactRoundedRectInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) depth_z: f32,
    /// [`RectInstance::stroke_width`] in device pixels.
    pub(crate) stroke_width: f32,
    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub(crate) clip_id: u32,
    /// [`pack_texel_scissor`] of the instance's scissor.
    pub(crate) scissor: [u32; 2],
}

const _: () = assert!(std::mem::size_of::<CompactRoundedRectInstance>() == 68);

impl CompactRoundedRectInstance {
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32,
            6 => Float32,
            7 => Uint32,
            8 => Uint32x2,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Ultra-compact 32-byte uniform circle for Early-Z Pass 2
/// (2× smaller than 64-byte `CircleInstance`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactCircleInstance {
    /// `[cx, cy, device_radius, depth_z]`
    pub(crate) center_radius_z: [f32; 4],
    pub(crate) color: [f32; 4],
}

impl CompactCircleInstance {
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Compact 60-byte axis-aligned glyph for early-Z pass 2, with its clip
/// slot and packed scissor (ADR-0427 §3).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactGlyphInstance {
    pub(crate) dst_rect: [f32; 4],
    pub(crate) atlas_z: [f32; 4],
    pub(crate) color: [f32; 4],
    /// Index into the segment's `@group(2)` `clip_table` (`0` = unclipped).
    pub(crate) clip_id: u32,
    /// [`pack_texel_scissor`] of the glyph's scissor.
    pub(crate) scissor: [u32; 2],
}

const _: () = assert!(std::mem::size_of::<CompactGlyphInstance>() == 60);

impl CompactGlyphInstance {
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Uint32,
            6 => Uint32x2,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

// =============================================================================
// Generic Instance Batch
// =============================================================================

/// Batch of instances ready for rendering
///
/// Groups instances by type for efficient rendering.
///
/// `Clone` is derived so that a recorded [`crate::record::command_ir::DrawSegment`] can be
/// snapshotted before replay.
#[derive(Debug, Clone)]
pub(crate) struct InstanceBatch<T> {
    /// Instance data
    pub(crate) instances: crate::record::budget::BudgetVec<T>,

    /// Maximum instances before auto-flush
    pub max_instances: usize,
}

impl<T> InstanceBatch<T> {
    /// Create a new instance batch
    #[must_use]
    pub(crate) fn new(max_instances: usize) -> Self {
        Self {
            instances: crate::record::budget::BudgetVec::unbounded_capacity(max_instances),
            max_instances,
        }
    }

    /// Add an instance to an unbounded replay-side scratch batch (`texture_batch`).
    ///
    /// Returns true if batch is full and should be flushed.
    #[must_use]
    pub(crate) fn add(&mut self, instance: T) -> bool {
        self.instances.push_unbounded(instance);
        self.instances.len() >= self.max_instances
    }

    /// Add an instance to a record-side budgeted batch.
    #[must_use]
    pub(crate) fn add_budgeted(
        &mut self,
        budget: &mut crate::record::budget::RecordingBudget,
        instance: T,
    ) -> bool {
        self.instances.push(budget, instance);
        self.instances.len() >= self.max_instances
    }

    /// Check if batch is empty
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Get number of instances
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.instances.len()
    }

    /// Clear an unbounded replay-side scratch batch.
    pub(crate) fn clear(&mut self) {
        self.instances.clear_unbounded();
    }

    /// Get instance data as byte slice
    pub(crate) fn as_bytes(&self) -> &[u8]
    where
        T: Pod,
    {
        bytemuck::cast_slice(&self.instances)
    }
}

impl<T> Default for InstanceBatch<T> {
    fn default() -> Self {
        Self::new(1024) // Default: 1024 instances per batch
    }
}
