//! Per-instance GPU data for the instanced pipelines: `RectInstance`,
//! `EllipticalRectInstance`, `ArcInstance`,
//! `TextureInstance` and `GlyphInstance`, and
//! `InstanceBatch<T>`, the growable run of one kind that a segment holds.
//!
//! Each primitive kind draws N instances of one mesh, a quad or a box in two parts
//! (`replay/quad.rs`), in a single indexed draw; an instance carries the shape's
//! local bounds, colour, radii and the 2×3 affine that maps it to device
//! space. Every instance type is `repr(C)` and `Pod`, so a batch uploads as
//! bytes, and each exposes the `wgpu::VertexBufferLayout` its pipeline is
//! built with.

use crate::record::{
    state_stack::{Fitted, NotSnapped},
    texel_read::TexelRead,
};
use bytemuck::{Pod, Zeroable};
use flui_foundation::geometry::Rect;
use flui_painting::styling::Color;
use flui_platform::SubpixelOrder;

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
/// the identity matrix and `t` is zero, so `device = local`.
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

/// Bit 2 of [`EllipticalRectInstance::shape_flags`]: the instance draws its box less the box
/// [`EllipticalRectInstance::inner_insets`] cuts from it.
pub(crate) const ELLIPTICAL_FLAG_RING: u32 = 4;

/// Bit 4 of [`EllipticalRectInstance::shape_flags`]: each side of the band has a colour of its own.
/// Bit 3 is the vertex stage's (`BOX_FLAG_MIDDLE`, `include/box_parts.wgsl`).
pub(crate) const ELLIPTICAL_FLAG_SIDES: u32 = 16;

const _: () = assert!(std::mem::size_of::<EllipticalRectInstance>() == 148);
// Location 8 reads `clip_id` and `shape_flags` as one `Uint32x2`.
const _: () = assert!(
    std::mem::offset_of!(EllipticalRectInstance, shape_flags)
        == std::mem::offset_of!(EllipticalRectInstance, clip_id) + 4
);

const _: () = assert!(std::mem::size_of::<ArcInstance>() == 80);

const _: () = assert!(std::mem::size_of::<CompactRoundedRectInstance>() == 68);

const _: () = assert!(std::mem::size_of::<GlyphInstance>() == 80);

const _: () = assert!(std::mem::size_of::<CompactGlyphInstance>() == 60);

/// The widest circular corner a box takes in the instanced SDFs that carry one
/// radius a corner: half its shorter side. The side of a box moved by a part of
/// a pixel is rounded, so a corner that was half of it may be an ulp more than
/// half of it now, which the slack takes in.
#[inline]
pub(crate) fn widest_circular_corner(bounds: Rect<f64>) -> f64 {
    const SLACK: f64 = 1e-9;
    let half = bounds.width().min(bounds.height()) * 0.5;
    half + half * SLACK
}

/// Whether a box and its four corner radii qualify for the direct circular-corner
/// instanced SDF route (`sdRoundedBox` / `sdRoundedSuperellipse`).
///
/// Both SDFs select the active corner by the box midpoint (`p.x > 0`, `p.y > 0`) and
/// carry one scalar radius per corner, so every corner must be circular (`x == y`),
/// non-negative, finite, and at most half the shorter side ([`widest_circular_corner`]).
#[inline]
pub(crate) fn is_direct_circular_box(
    bounds: Rect<f64>,
    radii: [flui_foundation::geometry::Radius<f64>; 4],
) -> bool {
    let fits = widest_circular_corner(bounds);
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

    /// A rounded rectangle whose bounds are on the device grid at `placement`,
    /// with per-corner radii in local units, clamped to the fitted size
    /// (ADR-0425 §4).
    #[must_use]
    pub(crate) fn rounded_rect_corners(
        placement: &FittedPlacement,
        color: Color,
        radii: [f32; 4],
    ) -> Self {
        let bounds = placement.bounds;
        let half = bounds[2].min(bounds[3]) * 0.5;
        Self {
            bounds,
            color: color.to_rgba_f32_array(),
            corner_radii: radii
                .map(|radius| ((f64::from(radius) * placement.radius_scale) as f32).min(half)),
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

    /// The ellipse the unit circle becomes under the column-major `columns` about `centre`, both
    /// in device pixels: a box whose radius is half its side (ADR-0427 §1). `None` where the
    /// ellipse does not pack in `f32`.
    ///
    /// Where `columns` keeps the circle a circle, whichever way it turns or mirrors it, the box is
    /// the circle's own under the identity, which the early-Z pass draws. Elsewhere it is the unit
    /// circle's under `columns`, whose field is the distance in the circle's own space.
    #[must_use]
    pub(crate) fn disc(columns: [f64; 4], centre: [f64; 2], color: Color) -> Option<Self> {
        // How far a circle's two axes may part and it stay one: in device pixels, and for a
        // circle under a pixel in radius as a share of it.
        const ROUND: f64 = 1e-3;
        let [a, b, c, d] = columns;
        let turned = (a - d).abs().max((b + c).abs());
        let mirrored = (a + d).abs().max((b - c).abs());
        let round = ROUND * a.hypot(b).max(c.hypot(d)).min(1.0);
        let (bounds, radius, transform, translate) = if turned.min(mirrored) <= round {
            let radius = a.hypot(b);
            let side = 2.0 * radius;
            let bounds = [centre[0] - radius, centre[1] - radius, side, side];
            (
                bounds.map(|v| v as f32),
                radius as f32,
                [1.0, 0.0, 0.0, 1.0],
                [0.0; 2],
            )
        } else {
            (
                [-1.0, -1.0, 2.0, 2.0],
                1.0,
                columns.map(|v| v as f32),
                centre.map(|v| v as f32),
            )
        };
        let is_packed = [bounds, transform]
            .as_flattened()
            .iter()
            .all(|v| v.is_finite())
            && translate.iter().all(|v| v.is_finite());
        is_packed.then(|| Self {
            bounds,
            color: color.to_rgba_f32_array(),
            corner_radii: [radius; 4],
            transform,
            transform_translate: translate,
            clip_id: 0,
            shape_flags: 0,
            stroke_width: 0.0,
        })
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
pub(crate) struct FittedPlacement {
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
    /// From a recorded radius to the units of `bounds`.
    radius_scale: f64,
}

impl FittedPlacement {
    #[must_use]
    pub(crate) fn new(fitted: &Fitted, scale: [f64; 2]) -> Self {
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
                radius_scale: scale[0],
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

    /// The factor that takes a recorded local length to the units of this
    /// placement's bounds.
    #[must_use]
    pub(crate) const fn radius_scale(&self) -> f64 {
        self.radius_scale
    }
}

/// Instance data for a rounded box whose corners are ellipses: the light
/// variant beside [`RectInstance`] (ADR-0427 §1), so that a box with circular
/// corners keeps its 84 bytes and its one-radius field. `rect_elliptical.wgsl`
/// intersects the box with each corner's ellipse wherever a point lies in that
/// corner's radius box, and draws the box's fill, a stroke centred on its
/// contour ([`Self::stroked`]) or the ring between it and a box nested in it
/// ([`Self::with_hole`]).
///
/// The placement is [`RectInstance`]'s: `bounds` in local units under the
/// affine `device = M * local + t`. `bounds` is the ink's box in every form,
/// so whatever reads an instance's extent reads `bounds` alone.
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

    /// [`RECT_FLAG_ALIASED`], [`ELLIPTICAL_FLAG_RING`], [`ELLIPTICAL_FLAG_SIDES`] or zero.
    pub shape_flags: u32,

    /// With [`ELLIPTICAL_FLAG_RING`], the hole: the box nested in `bounds` whose sides lie
    /// `[left, top, right, bottom]` inside it, in the units of `bounds`. With
    /// [`ELLIPTICAL_FLAG_SIDES`], the widths of the sides, hole or none.
    pub inner_insets: [f32; 4],

    /// The bits of the horizontal and of the vertical semi-axis of each corner of the hole, in the
    /// order and units of `radii_x`.
    ///
    /// With [`ELLIPTICAL_FLAG_SIDES`], the colours of the left and the top side, then of the right
    /// and the bottom one, each four half floats: the corners of that hole are the outer ones less
    /// the widths beside them, which the shader takes itself.
    pub hole: [[u32; 4]; 2],

    /// The width of a stroke centred on the contour, in the units of `bounds`: it covers
    /// every point within half the width of the contour, which lies half the width inside
    /// `bounds`. Zero fills.
    pub stroke_width: f32,
}

/// Corner semi-axes in recorded units, taken to the units of an instance's bounds by
/// `radius_scale` and each cut to `side`, the extent of the box along that axis.
fn scaled_radii(radii: [f64; 4], radius_scale: f64, side: f32) -> [f32; 4] {
    radii.map(|radius| ((radius * radius_scale) as f32).min(side))
}

/// `color` as four half floats, two to a word as `unpack2x16float` reads them. The channels of a
/// colour, a wide gamut's included, lie within the largest half float (ADR-0470).
fn half_floats(color: Color) -> [u32; 2] {
    let [r, g, b, a] = color
        .to_rgba_f32_array()
        .map(|channel| u32::from(half::f16::from_f32(channel).to_bits()));
    [r | g << 16, b | a << 16]
}

impl EllipticalRectInstance {
    /// A box placed as `placed`, a [`RectInstance`] built for the same box
    /// with zero radii, its colour, clip and flags kept, whose corners are
    /// `x` and `y` in recorded units, which `radius_scale` takes to the units
    /// of its bounds. A radius longer than its side is cut to the side.
    #[must_use]
    pub(crate) fn placed_as(
        placed: &RectInstance,
        radius_scale: f64,
        x: [f64; 4],
        y: [f64; 4],
    ) -> Self {
        let [_, _, width, height] = placed.bounds;
        Self {
            bounds: placed.bounds,
            color: placed.color,
            radii_x: scaled_radii(x, radius_scale, width),
            radii_y: scaled_radii(y, radius_scale, height),
            transform: placed.transform,
            transform_translate: placed.transform_translate,
            clip_id: placed.clip_id,
            shape_flags: placed.shape_flags & RECT_FLAG_ALIASED,
            inner_insets: [0.0; 4],
            hole: [[0; 4]; 2],
            stroke_width: 0.0,
        }
    }

    /// Draws the stroke of `width` units of `bounds` centred on the contour of the box
    /// `bounds` deflated by half the width, whose corners are this instance's radii,
    /// instead of filling `bounds`.
    #[must_use]
    pub(crate) const fn stroked(mut self, width: f32) -> Self {
        self.stroke_width = width;
        self
    }

    /// Draws `bounds` less the box whose sides lie `insets` (`[left, top, right, bottom]`,
    /// in the units of `bounds`) inside it, whose corners are `x` and `y` in recorded
    /// units, scaled by `radius_scale` and each cut to the side of `bounds`: one longer than the
    /// hole's own side keeps its arc, which that side cuts. The hole must nest in the box: the
    /// shader takes the hole's coverage from the box's.
    #[must_use]
    pub(crate) fn with_hole(
        mut self,
        insets: [f64; 4],
        radius_scale: f64,
        x: [f64; 4],
        y: [f64; 4],
    ) -> Self {
        let [_, _, width, height] = self.bounds;
        self.inner_insets = insets.map(|inset| inset as f32);
        self.hole = [
            scaled_radii(x, radius_scale, width).map(f32::to_bits),
            scaled_radii(y, radius_scale, height).map(f32::to_bits),
        ];
        self.shape_flags |= ELLIPTICAL_FLAG_RING;
        self
    }

    /// Draws the band of a border whose sides are `widths` wide (`[left, top, right, bottom]`, in
    /// the units of `bounds`), each in its colour. The band is `bounds` less the hole the widths
    /// leave, or all of it where `has_hole` says they leave none.
    #[must_use]
    pub(crate) fn with_sides(
        mut self,
        widths: [f64; 4],
        colors: [Color; 4],
        has_hole: bool,
    ) -> Self {
        self.inner_insets = widths.map(|width| width as f32);
        let [left, top, right, bottom] = colors.map(half_floats);
        self.hole = [
            [left[0], left[1], top[0], top[1]],
            [right[0], right[1], bottom[0], bottom[1]],
        ];
        self.shape_flags |= ELLIPTICAL_FLAG_SIDES;
        if has_hole {
            self.shape_flags |= ELLIPTICAL_FLAG_RING;
        }
        self
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Get wgpu vertex buffer layout for instance data (148 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x4,
            7 => Float32x2,
            // `clip_id` and `shape_flags` in one location, so that every
            // location stays under 13: the pipeline builds on a device whose
            // `max_vertex_attributes` is 13, which the painter's test
            // `a_device_of_two_fragment_uniforms_draws_under_a_clip_mask` requests.
            8 => Uint32x2,
            9 => Float32x4,
            10 => Uint32x4,
            11 => Uint32x4,
            12 => Float32,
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
/// The vertex shader applies
/// `device = M * local + t` where:
/// - `M` is the 2×2 linear part stored column-major in `transform`:
///   `[a, b, c, d]` → x-column `(a, b)`, y-column `(c, d)`.
/// - `t` is the translation stored in `transform_translate.xy` — the device
///   **center**, added AFTER M so the linear part never scales it.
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

    /// Premultiplied tint `[r, g, b, a]` in `0.0..=1.0`.
    pub tint: [f32; 4],

    /// Vertical basis `[yx, yy]` in device pixels.
    pub axis_y: [f32; 2],

    /// `[clip_id, read]` where `clip_id` indexes `@group(2)` `clip_table`
    /// (`0` = unclipped) and `read` is [`TexelRead::bits`].
    pub clip_and_read: [u32; 2],

    /// [`TexelRead::near`].
    pub near: [f32; 4],

    /// [`TexelRead::far`].
    pub far: [f32; 4],
}

static_assertions::const_assert_eq!(std::mem::size_of::<TextureInstance>(), 96);

impl TextureInstance {
    /// A quad over `dst_rect` showing `src_uv` of a texture, every texel of it as its sampler
    /// reads it, times the premultiplied `tint`.
    #[must_use]
    pub(crate) fn new(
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
            clip_and_read: [0; 2],
            near: [0.0; 4],
            far: [0.0; 4],
        }
        .with_read(TexelRead::WHOLE)
    }

    /// Attach a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_and_read[0] = clip_id;
        self
    }

    /// The same quad reading its texels as `read` says.
    #[must_use]
    pub(crate) const fn with_read(mut self, read: TexelRead) -> Self {
        let TexelRead { bits, near, far } = read;
        self.clip_and_read[1] = bits;
        self.near = near;
        self.far = far;
        self
    }

    /// Set a validated device-space affine quad while preserving UV and clip.
    pub(crate) fn with_quad(mut self, origin: [f32; 2], x: [f32; 2], y: [f32; 2]) -> Self {
        self.origin_and_x = [origin[0], origin[1], x[0], x[1]];
        self.axis_y = y;
        self
    }

    /// Whether a side of the quad leaves parts of pixels uncovered.
    pub(crate) const fn has_smooth_sides(&self) -> bool {
        TexelRead::has_smooth_sides(self.clip_and_read[1])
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

    /// Get wgpu vertex buffer layout for instance data (96 bytes).
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x2,
            6 => Uint32x2,
            7 => Float32x4,
            8 => Float32x4,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// What a glyph quad samples and how its coverage is drawn: lane 2 of
/// [`GlyphInstance::atlas`], which the glyph shaders read as an integer
/// (`include/glyph_page.wgsl`), a bit field of the [`GlyphPageKind`], the [`GlyphPageInk`] and
/// the stripes the glyph is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GlyphPage {
    kind: GlyphPageKind,
    ink: GlyphPageInk,
    /// The order of the display's stripes, for a glyph of [`GlyphPageKind::Stripes`] that takes
    /// them; `None` for one drawn in grays.
    stripes: Option<SubpixelOrder>,
}

/// The texels a glyph quad samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlyphPageKind {
    /// A coverage mask, drawn in what its [`GlyphPageInk`] says.
    Mask,
    /// A colour image, drawn as the atlas holds it.
    Color,
    /// A colour image's alpha, tinted by the instance colour.
    ColorSilhouette,
    /// A 3-channel distance field, drawn as a mask is.
    Msdf,
    /// The coverage of a pixel's three stripes, whose middle one is the mask: drawn as a mask
    /// is unless the glyph takes stripes (ADR-0528 §1).
    Stripes,
}

/// What the coverage of a glyph that is no colour image is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlyphPageInk {
    /// The instance's colour, corrected for the blend of text (ADR-0471 §1).
    Text,
    /// The instance's colour, as the atlas holds the coverage: a text shadow's.
    Shadow,
    /// The gradient whose header the instance names where its colour stands, corrected as text
    /// in the colour it has there (ADR-0509 §5).
    Gradient,
}

impl GlyphPage {
    /// `kind`, its coverage corrected where it has coverage.
    #[must_use]
    pub(crate) const fn new(kind: GlyphPageKind) -> Self {
        Self {
            kind,
            ink: GlyphPageInk::Text,
            stripes: None,
        }
    }

    /// The page with its coverage drawn in `ink`; a colour image has no coverage.
    const fn in_ink(self, ink: GlyphPageInk) -> Self {
        match self.kind {
            GlyphPageKind::Color | GlyphPageKind::ColorSilhouette => self,
            GlyphPageKind::Mask | GlyphPageKind::Msdf | GlyphPageKind::Stripes => {
                Self { ink, ..self }
            }
        }
    }

    /// The page drawn in stripes of `order`, or in grays for `None`: `None` for a page that
    /// holds no stripes, and for a shadow's, which is drawn in grays.
    #[must_use]
    pub(crate) const fn in_stripes(self, order: Option<SubpixelOrder>) -> Option<Self> {
        match (self.kind, self.ink) {
            (GlyphPageKind::Stripes, GlyphPageInk::Text | GlyphPageInk::Gradient) => Some(Self {
                stripes: order,
                ..self
            }),
            _ => None,
        }
    }

    /// The texels the quad samples.
    #[must_use]
    pub(crate) const fn kind(self) -> GlyphPageKind {
        self.kind
    }

    /// The page drawn as a silhouette (ADR-0309 §3): a colour image's
    /// alpha tinted by the instance colour, as a text shadow inks an emoji;
    /// a mask or a distance field already tints by the colour and draws its
    /// coverage uncorrected, since a shadow's blur and colour come after its
    /// silhouette is drawn. A silhouette's silhouette is itself.
    #[must_use]
    pub(crate) const fn silhouette(self) -> Self {
        match self.kind {
            GlyphPageKind::Color | GlyphPageKind::ColorSilhouette => {
                Self::new(GlyphPageKind::ColorSilhouette)
            }
            GlyphPageKind::Mask | GlyphPageKind::Msdf | GlyphPageKind::Stripes => Self {
                stripes: None,
                ..self.in_ink(GlyphPageInk::Shadow)
            },
        }
    }

    /// The highest bit of the lane, `GLYPH_GRADIENT` of the shaders.
    const GRADIENT_BIT: u8 = 64;
    const SHADOW_BIT: u8 = 4;
    const STRIPES_BIT: u8 = 8;
    const RGB_BIT: u8 = 16;
    const BGR_BIT: u8 = 32;

    /// The bits the shaders read.
    const fn bits(self) -> u8 {
        let kind = match self.kind {
            GlyphPageKind::Mask => 0,
            GlyphPageKind::Color => 1,
            GlyphPageKind::ColorSilhouette => 2,
            GlyphPageKind::Msdf => 3,
            GlyphPageKind::Stripes => Self::STRIPES_BIT,
        };
        let ink = match self.ink {
            GlyphPageInk::Text => 0,
            GlyphPageInk::Shadow => Self::SHADOW_BIT,
            GlyphPageInk::Gradient => Self::GRADIENT_BIT,
        };
        let stripes = match self.stripes {
            None => 0,
            Some(SubpixelOrder::Rgb) => Self::RGB_BIT,
            Some(SubpixelOrder::Bgr) => Self::BGR_BIT,
        };
        kind | ink | stripes
    }

    /// The page as lane 2 of [`GlyphInstance::atlas`].
    #[must_use]
    pub(crate) fn lane(self) -> f32 {
        f32::from(self.bits())
    }

    /// Whether `lane` is one of a page drawn in a gradient. One comparison: a moved recording asks
    /// it of every glyph.
    const fn lane_is_gradient(lane: f32) -> bool {
        lane >= Self::GRADIENT_BIT as f32
    }

    /// The page `lane` holds; `None` for a value [`Self::lane`] never writes.
    #[must_use]
    pub(crate) fn from_lane(lane: f32) -> Option<Self> {
        let bits = lane as u8;
        let kind = match bits & (Self::STRIPES_BIT | 3) {
            0 => GlyphPageKind::Mask,
            1 => GlyphPageKind::Color,
            2 => GlyphPageKind::ColorSilhouette,
            3 => GlyphPageKind::Msdf,
            Self::STRIPES_BIT => GlyphPageKind::Stripes,
            _ => return None,
        };
        let ink = match bits & (Self::SHADOW_BIT | Self::GRADIENT_BIT) {
            0 => GlyphPageInk::Text,
            Self::SHADOW_BIT => GlyphPageInk::Shadow,
            Self::GRADIENT_BIT => GlyphPageInk::Gradient,
            _ => return None,
        };
        let page = Self::new(kind).in_ink(ink);
        let page = match bits & (Self::RGB_BIT | Self::BGR_BIT) {
            0 => page,
            Self::RGB_BIT => page.in_stripes(Some(SubpixelOrder::Rgb))?,
            Self::BGR_BIT => page.in_stripes(Some(SubpixelOrder::Bgr))?,
            _ => return None,
        };
        (page.lane() == lane).then_some(page)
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
    /// Atlas texel origin `[u, v]`, the [`GlyphPage`] in lane 2
    /// ([`GlyphPage::lane`]), and in lane 3 an MSDF glyph's edge bias: the
    /// texels its outline grows by on each side in the field's canonical
    /// size, `0.0` for every other page.
    pub atlas: [f32; 4],
    /// Straight-alpha colour `[r, g, b, a]`, opacity already folded into
    /// `a`. A colour-page glyph uses only `a`, and one drawn in a gradient holds
    /// `[place x, place y, header, a]` ([`Self::in_gradient`]).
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
    /// Whether the glyph is coverage drawn in the instance's one colour: neither the texels of a
    /// colour image nor a gradient.
    pub(crate) fn is_in_its_own_colour(&self) -> bool {
        let lane = self.atlas[2];
        !GlyphPage::lane_is_gradient(lane)
            && GlyphPage::from_lane(lane).is_some_and(|page| page.kind != GlyphPageKind::Color)
    }

    /// A glyph quad covering `dst_rect` in device pixels, sampled from a
    /// mask or colour `page` at texel `(u, v)`.
    #[must_use]
    #[inline]
    pub(crate) fn with_rgba(
        dst_rect: [f32; 4],
        atlas_texel: [u32; 2],
        page: GlyphPage,
        color: [f32; 4],
    ) -> Self {
        Self {
            dst_rect,
            atlas: [
                atlas_texel[0] as f32,
                atlas_texel[1] as f32,
                page.lane(),
                0.0,
            ],
            color,
            transform: [1.0, 0.0, 0.0, 1.0],
            origin: [0.0; 3],
            clip_id: 0,
        }
    }

    /// A glyph quad sampled from an MSDF slot on the `Rgba8Unorm` atlas page,
    /// its outline grown by `edge_bias` canonical texels on each side: the
    /// synthetic bold the glyph's own size adds over what the slot's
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
            atlas: [
                atlas_texel[0] as f32,
                atlas_texel[1] as f32,
                GlyphPage::new(GlyphPageKind::Msdf).lane(),
                edge_bias,
            ],
            color,
            transform: [1.0, 0.0, 0.0, 1.0],
            origin: [0.0; 3],
            clip_id: 0,
        }
    }

    /// The page this quad samples; `None` for a lane no constructor wrote.
    #[must_use]
    pub(crate) fn page(&self) -> Option<GlyphPage> {
        GlyphPage::from_lane(self.atlas[2])
    }

    /// Samples `page` from now on, one that lies where the quad's did.
    pub(crate) fn set_page(&mut self, page: GlyphPage) {
        self.atlas[2] = page.lane();
    }

    /// The quad drawn as a silhouette ([`GlyphPage::silhouette`]).
    #[must_use]
    pub(crate) fn silhouette(mut self) -> Self {
        if let Some(page) = self.page() {
            self.atlas[2] = page.silhouette().lane();
        }
        self
    }

    /// The quad drawn in the gradient whose header stands at `header` of the segment's stops
    /// (`GradientHeader`), its corner at `place` in the gradient's box; the alpha it had is
    /// kept, over the gradient's own. A colour image takes no gradient.
    #[must_use]
    pub(crate) fn in_gradient(mut self, header: u32, place: [f32; 2]) -> Self {
        let Some(page) = self.page() else {
            return self;
        };
        let page = page.in_ink(GlyphPageInk::Gradient);
        if page.ink == GlyphPageInk::Gradient {
            self.atlas[2] = page.lane();
            self.color = [place[0], place[1], header as f32, self.color[3]];
        }
        self
    }

    /// Where the header of the gradient the quad is drawn in stands among the segment's stops;
    /// `None` for a quad in a colour.
    #[must_use]
    pub(crate) fn gradient_header(&self) -> Option<u32> {
        GlyphPage::lane_is_gradient(self.atlas[2]).then_some(self.color[2] as u32)
    }

    /// The quad where the stops its header stands among come after `base` others.
    #[must_use]
    pub(crate) fn with_stops_after(mut self, base: u32) -> Self {
        if let Some(header) = self.gradient_header() {
            self.color[2] = (header + base) as f32;
        }
        self
    }

    /// The quad with its header counted from the stop at `base`; `None` for a header before it.
    #[must_use]
    pub(crate) fn with_stops_from(mut self, base: u32) -> Option<Self> {
        if let Some(header) = self.gradient_header() {
            self.color[2] = header.checked_sub(base)? as f32;
        }
        Some(self)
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

/// Linear gradient instance data for GPU instancing (112 bytes).
pub(crate) use crate::record::effects::LinearGradientInstance;

impl LinearGradientInstance {
    /// Get wgpu vertex buffer layout for instance data.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // linear parameter
            4 => Float32x4, // horizontal corner radii
            5 => Uint32x4,  // [stop_count, stop_offset, clip_id, flags]
            6 => Float32x4, // local-to-device linear part
            7 => Float32x4, // local-to-device translation
            8 => Float32x4, // vertical corner radii
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Radial gradient instance data for GPU instancing (128 bytes).
pub(crate) use crate::record::effects::RadialGradientInstance;

impl RadialGradientInstance {
    /// Get wgpu vertex buffer layout for instance data.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // radial center, radius, tile mode
            4 => Float32x4, // horizontal corner radii
            5 => Uint32x4,  // [stop_count, stop_offset, clip_id, flags]
            6 => Float32x4, // local-to-device linear part
            7 => Float32x4, // local-to-device translation
            8 => Float32x4, // focal centre, initial radius, inverse scale
            9 => Float32x4, // vertical corner radii
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Sweep gradient instance data for GPU instancing (112 bytes).
pub(crate) use crate::record::effects::SweepGradientInstance;

impl SweepGradientInstance {
    /// Get wgpu vertex buffer layout for instance data.
    #[must_use]
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // sweep center and angles
            4 => Float32x4, // horizontal corner radii
            5 => Uint32x4,  // [stop_count, stop_offset, clip_id, flags]
            6 => Float32x4, // local-to-device linear part
            7 => Float32x4, // local-to-device translation
            8 => Float32x4, // vertical corner radii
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
            // Shadow flags and clip entry, early-Z depth bits (location 9)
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

#[cfg(test)]
mod disc_tests {
    use flui_painting::styling::Color;

    use super::RectInstance;

    const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    /// A map that keeps a circle one leaves a box in device pixels, which the early-Z pass draws.
    #[test]
    fn a_circle_turned_or_mirrored_is_a_box_of_the_device() {
        let (sin, cos) = 0.7_f64.sin_cos();
        let maps = [
            ("scaled", [20.0, 0.0, 0.0, 20.0]),
            ("turned", [20.0 * cos, 20.0 * sin, -20.0 * sin, 20.0 * cos]),
            ("a quarter turn", [0.0, 20.0, -20.0, 0.0]),
            ("half a turn", [-20.0, 0.0, 0.0, -20.0]),
            ("mirrored", [-20.0, 0.0, 0.0, 20.0]),
            (
                "mirrored and turned",
                [20.0 * cos, 20.0 * sin, 20.0 * sin, -20.0 * cos],
            ),
        ];
        for (name, columns) in maps {
            let disc = RectInstance::disc(columns, [100.0, 50.0], Color::RED).expect(name);
            assert_eq!(disc.transform, IDENTITY, "{name}");
            assert_eq!(disc.transform_translate, [0.0; 2], "{name}");
            assert_eq!(disc.bounds, [80.0, 30.0, 40.0, 40.0], "{name}");
            assert_eq!(disc.corner_radii, [20.0; 4], "{name}");
        }
    }

    #[test]
    fn an_oval_is_the_unit_circle_under_its_map() {
        for columns in [
            [20.0, 0.0, 0.0, 10.0],
            [20.0, 0.0, 0.0, 20.01],
            [20.0, 0.0, 5.0, 20.0],
        ] {
            let disc = RectInstance::disc(columns, [100.0, 50.0], Color::RED).expect("it packs");
            assert_eq!(disc.bounds, [-1.0, -1.0, 2.0, 2.0], "{columns:?}");
            assert_eq!(disc.corner_radii, [1.0; 4], "{columns:?}");
            assert_eq!(disc.transform, columns.map(|v| v as f32), "{columns:?}");
            assert_eq!(disc.transform_translate, [100.0, 50.0], "{columns:?}");
        }
    }

    #[test]
    fn a_disc_past_f32_is_refused() {
        for (columns, centre) in [
            ([1e39, 0.0, 0.0, 1e39], [0.0, 0.0]),
            ([1e39, 0.0, 0.0, 1.0], [0.0, 0.0]),
            ([1.0, 0.0, 0.0, 1.0], [1e39, 0.0]),
            ([1.0, 0.0, 0.0, 2.0], [0.0, 1e39]),
        ] {
            assert!(
                RectInstance::disc(columns, centre, Color::RED).is_none(),
                "{columns:?} about {centre:?}"
            );
        }
    }
}
