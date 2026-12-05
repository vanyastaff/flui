//! Per-instance GPU data for the instanced pipelines: `RectInstance`,
//! `CircleInstance`, `ArcInstance`, `TextureInstance` and `GlyphInstance`, and
//! `InstanceBatch<T>`, the growable run of one kind that a segment holds.
//!
//! Each primitive kind draws N instances of one shared unit quad in a single
//! `draw_indexed(6 indices, N instances)`; an instance carries the shape's
//! local bounds, colour, radii and the 2×3 affine that maps it to device
//! space. Every instance type is `repr(C)` and `Pod`, so a batch uploads as
//! bytes, and each exposes the `wgpu::VertexBufferLayout` its pipeline is
//! built with.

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

    /// Paint's aliased edge flag (`1` = hard edge, `0` = anti-aliased).
    pub aliased: u32,
}

impl RectInstance {
    /// Create a simple rectangular instance (baked-AABB fast path).
    #[must_use]
    pub(crate) fn rect(rect: Rect<f64>, color: Color) -> Self {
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
            aliased: 0,
        }
    }

    /// Marks this instance's own edge as hard, skipping the SDF's
    /// anti-aliasing (`Paint::anti_alias == false`).
    #[must_use]
    pub(crate) const fn aliased(mut self) -> Self {
        self.aliased = 1;
        self
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.clip_id = clip_id;
        self
    }

    /// Create an instance with per-corner radii (baked-AABB fast path).
    #[must_use]
    pub(crate) fn rounded_rect_corners(
        rect: Rect<f64>,
        color: Color,
        top_left: f32,
        top_right: f32,
        bottom_right: f32,
        bottom_left: f32,
    ) -> Self {
        Self {
            bounds: [
                (rect.left() as f32),
                (rect.top() as f32),
                (rect.width() as f32),
                (rect.height() as f32),
            ],
            color: color.to_rgba_f32_array(),
            corner_radii: [top_left, top_right, bottom_right, bottom_left],
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 2],
            clip_id: 0,
            aliased: 0,
        }
    }

    /// Create an instance for a rotated or skewed rect/rrect (affine path).
    #[must_use]
    pub(crate) fn with_affine_transform(
        local_bounds: [f32; 4],
        color: Color,
        corner_radii: [f32; 4],
        linear_cols: [f32; 4],
        translation: [f32; 2],
    ) -> Self {
        Self {
            bounds: local_bounds,
            color: color.to_rgba_f32_array(),
            corner_radii,
            transform: linear_cols,
            transform_translate: translation,
            clip_id: 0,
            aliased: 0,
        }
    }

    /// Get wgpu vertex buffer layout for instance data (80 bytes).
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x2,
            7 => Uint32,
            8 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<RectInstance>() as wgpu::BufferAddress,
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
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x2,
            6 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<CircleInstance>() as wgpu::BufferAddress,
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

    /// Translation: `[tx, ty, 0, 0]` = the device center `M_w * center_local + t_w`.
    /// Added AFTER `M` in the shader, so the linear part never scales it.
    /// The `.zw` lanes are padding for 16-byte vec4 alignment.
    pub transform_translate: [f32; 4],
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
            transform_translate: [translation[0], translation[1], 0.0, 0.0],
        }
    }

    // `ArcInstance::ellipse(...)` was deleted (zero call sites).
    // Re-lands with a concrete consumer when needed. All SrcOver arcs now use
    // `with_affine_transform`; an elliptical arc folds `M_world * diag(rx, ry)`
    // into `linear_cols` (mirroring `oval`).

    /// Get wgpu vertex buffer layout for instance data.
    ///
    /// Locations 2–5 carry the shared per-instance data. Location 6 is the
    /// new `transform_translate` field appended at the end of the struct;
    /// appending keeps all existing field offsets byte-identical.
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            // Center + radius [0, 0, radius, _] (location 2)
            2 => Float32x4,
            // Angles [start, sweep, 0, 0] (location 3)
            3 => Float32x4,
            // Color [r, g, b, a] (location 4)
            4 => Float32x4,
            // 2×2 linear affine [a, b, c, d] column-major (location 5)
            5 => Float32x4,
            // Affine translation [tx, ty, 0, 0] (location 6)
            6 => Float32x4,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ArcInstance>() as wgpu::BufferAddress,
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
    /// Device origin and horizontal basis [ox, oy, xx, xy].
    pub origin_and_x: [f32; 4],

    /// Source UV coordinates [u_min, v_min, u_max, v_max] in 0-1 range
    /// For whole texture: [0.0, 0.0, 1.0, 1.0]
    /// For atlas region: [u_start, v_start, u_end, v_end]
    pub src_uv: [f32; 4],

    /// Color tint [r, g, b, a] in 0-1 range
    /// Use [1.0, 1.0, 1.0, 1.0] for no tint
    pub tint: [f32; 4],

    /// Vertical basis [yx, yy, 0, 0] in device pixels.
    pub axis_y: [f32; 4],

    /// SDF clip rounded rectangle, same layout and sentinel as
    /// [`RectInstance::clip_rrect`]: `[x, y, width, height, radius_tl,
    /// radius_tr, radius_br, radius_bl]`, all zeros meaning no clip.
    ///
    /// A circular clip is this slot with every radius at half the shorter
    /// side — and because the fragment shader evaluates it as a signed
    /// distance rather than tessellating it, that is an exact circle, not a
    /// Bézier approximation of one.
    pub clip_rrect: [f32; 8],

    /// Clip-kind flag selecting which SDF to evaluate against `clip_rrect`.
    /// `0` none, `1` rounded box, `2` rounded superellipse — identical
    /// encoding to [`RectInstance::clip_kind`], including the `[u32; 4]`
    /// padding for 16-byte vec4 alignment. Slot 1 is the texture source mode:
    /// 0 unchanged, 1 ignore sampled alpha, 2 premultiply straight texel taps
    /// before bilinear filtering. Slot 2 retains the clip hard-edge flag.
    pub clip_kind: [u32; 4],
    /// Device-to-clip-local linear part: `[a, b, c, d]`, columns first.
    ///
    /// The clip's bounds and radii are in the space the caller set them in;
    /// this maps a device-space fragment position back there. Identity is
    /// `[1, 0, 0, 1]`.
    pub clip_device_to_local: [f32; 4],
    /// Device-to-clip-local translation, padded to a `vec4` attribute:
    /// `[tx, ty, 0, 0]`.
    pub clip_local_origin: [f32; 4],
    /// Original decoded image region in texture UVs, independent of source crop.
    /// Bilinear taps clamp to this image's texels rather than atlas gutters.
    pub original_image_uv: [f32; 4],
}

impl TextureInstance {
    /// Declare an opaque source whose sampled alpha channel is ignored.
    /// Apply after recording the clip, which populates the same packed slot.
    pub(crate) fn with_opaque_source(mut self) -> Self {
        self.clip_kind[1] = 1;
        self
    }

    /// Bilinear straight sources interpolate premultiplied coverage, so the
    /// shader output and opacity tint must both use the premultiplied path.
    /// Apply after recording the clip, which populates this packed slot.
    pub(crate) fn with_linear_straight_source(mut self) -> Self {
        self.clip_kind[1] = 2;
        let alpha = self.tint[3];
        self.tint = [
            self.tint[0] * alpha,
            self.tint[1] * alpha,
            self.tint[2] * alpha,
            alpha,
        ];
        self
    }

    pub(crate) fn filters_straight_as_premultiplied(&self) -> bool {
        self.clip_kind[1] == 2
    }

    /// Create a simple textured quad instance
    ///
    /// # Arguments
    /// * `dst_rect` - Destination rectangle in screen coordinates
    /// * `tint` - Color tint (use Color::WHITE for no tint)
    #[must_use]
    pub(crate) fn new(dst_rect: flui_foundation::geometry::Rect<f64>, tint: Color) -> Self {
        Self {
            origin_and_x: [
                (dst_rect.left() as f32),
                (dst_rect.top() as f32),
                (dst_rect.width() as f32),
                0.0,
            ],
            src_uv: [0.0, 0.0, 1.0, 1.0], // Full texture
            tint: tint.to_rgba_f32_array(),
            axis_y: [0.0, dst_rect.height() as f32, 0.0, 0.0], // No rotation
            clip_rrect: [0.0; 8],
            clip_kind: [0; 4],
            clip_device_to_local: [1.0, 0.0, 0.0, 1.0],
            clip_local_origin: [0.0; 4],
            original_image_uv: [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// Create a textured quad with custom UV coordinates (for texture atlas)
    ///
    /// # Arguments
    /// * `dst_rect` - Destination rectangle in screen coordinates
    /// * `src_uv` - Source UV rectangle [u_min, v_min, u_max, v_max]
    /// * `tint` - Color tint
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
            axis_y: [0.0, dst_rect.height() as f32, 0.0, 0.0],
            clip_rrect: [0.0; 8],
            clip_kind: [0; 4],
            clip_device_to_local: [1.0, 0.0, 0.0, 1.0],
            clip_local_origin: [0.0; 4],
            original_image_uv: [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// Create a textured quad with custom UV and a raw `[f32; 4]` tint.
    ///
    /// Used by the offscreen-layer composite path, which needs a fractional
    /// premultiplied tint `(C.r*O, C.g*O, C.b*O, O)`. The shader multiplies the sampled texel by
    /// this tint (`tex_color * in.tint`).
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
            axis_y: [0.0, dst_rect.height() as f32, 0.0, 0.0],
            clip_rrect: [0.0; 8],
            clip_kind: [0; 4],
            clip_device_to_local: [1.0, 0.0, 0.0, 1.0],
            clip_local_origin: [0.0; 4],
            original_image_uv: [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// Set a validated device-space affine quad while preserving UV and clip.
    pub(crate) fn with_quad(mut self, origin: [f32; 2], x: [f32; 2], y: [f32; 2]) -> Self {
        self.origin_and_x = [origin[0], origin[1], x[0], x[1]];
        self.axis_y = [y[0], y[1], 0.0, 0.0];
        self
    }

    pub(crate) fn with_original_image_uv(mut self, bounds: [f32; 4]) -> Self {
        self.original_image_uv = bounds;
        self
    }

    pub(crate) fn corners(&self) -> [[f32; 2]; 4] {
        let [ox, oy, xx, xy] = self.origin_and_x;
        let [yx, yy, _, _] = self.axis_y;
        [
            [ox, oy],
            [ox + xx, oy + xy],
            [ox + xx + yx, oy + xy + yy],
            [ox + yx, oy + yy],
        ]
    }

    /// Get wgpu vertex buffer layout for instance data
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            // Device origin and x basis (location 2)
            2 => Float32x4,
            // Source UV (location 3)
            3 => Float32x4,
            // Tint color (location 4)
            4 => Float32x4,
            // Device y basis (location 5)
            5 => Float32x4,
            // Clip rrect part 1: [x, y, width, height] (location 6)
            6 => Float32x4,
            // Clip rrect part 2: [radius_tl, radius_tr, radius_br, radius_bl] (location 7)
            7 => Float32x4,
            // Clip/source flags: [kind, source mode, hard, _pad] (location 8)
            8 => Uint32x4,
            // Device-to-clip-local linear part (location 9)
            9 => Float32x4,
            // Device-to-clip-local translation, padded (location 10)
            10 => Float32x4,
            // Original full image UV region (location 11)
            11 => Float32x4,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<TextureInstance>() as wgpu::BufferAddress,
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
    /// Atlas texel origin `[u, v]` and the page kind in lane 2 (`0` mask,
    /// `1` colour, `2` colour page as coverage); lane 3 unused.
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

    /// The quad drawn as a silhouette (ADR-0309 §3): a colour-page glyph's
    /// coverage, its alpha, tinted by the instance colour (page kind `2`),
    /// as a text shadow inks an emoji. A mask glyph is a silhouette already.
    #[must_use]
    pub(crate) fn silhouette(mut self, color_page: bool) -> Self {
        if color_page {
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
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x3,
            7 => Uint32,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GlyphInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// An instance type that can carry the active SDF clip.
///
/// Exists so [`GpuStateStack::apply_active_clip`] can decide *once* which of
/// the two clip slots wins and hand the answer to any instance kind, instead
/// of each batch re-deriving that branch order and drifting from the others.
///
/// [`GpuStateStack::apply_active_clip`]: crate::record::state_stack::GpuStateStack::apply_active_clip
/// Reduce the 12-slot rounded-superellipse clip to the 8-slot form every
/// clip-capable instance stores.
///
/// The 12-slot form carries `(rx, ry)` per corner; an instance slot holds one
/// radius per corner, so each pair is averaged. This lived as six identical
/// copies — one per `ClippableInstance` impl — before it was a function.
///
/// Returns the all-zero "no clip" sentinel unchanged.
pub(crate) fn reduce_superellipse_clip(c: [f32; 12]) -> [f32; 8] {
    let is_empty = c == [0.0; 12];
    if is_empty {
        return [0.0; 8];
    }
    [
        c[0],
        c[1],
        c[2],
        c[3],
        f32::midpoint(c[4], c[5]),
        f32::midpoint(c[6], c[7]),
        f32::midpoint(c[8], c[9]),
        f32::midpoint(c[10], c[11]),
    ]
}

pub(crate) trait ClippableInstance {
    /// Store the active clip, or clear the slot when no clip is active.
    ///
    /// One method rather than a per-kind pair: the clip slot has one layout
    /// across every instance type, so a two-method form would make each
    /// implementor re-derive the kind flag and the superellipse reduction.
    ///
    /// Every implementor but [`RectInstance`] writes the slot verbatim;
    /// `impl_clippable_instance!` below holds that one body.
    #[must_use]
    fn with_clip(self, clip: crate::record::state_stack::ResolvedClip) -> Self;
}

/// Generate the verbatim `with_clip` body for instance types whose
/// `clip_kind` has the clip as its only writer.
///
/// [`RectInstance`] is not in this list: it shares lane 1 of `clip_kind` with
/// the paint's aliased flag and writes the slot by hand.
macro_rules! impl_clippable_instance {
    ($($instance:ty),* $(,)?) => {
        $(
            impl ClippableInstance for $instance {
                fn with_clip(mut self, clip: crate::record::state_stack::ResolvedClip) -> Self {
                    self.clip_rrect = clip.rrect;
                    self.clip_kind = clip.kind;
                    self.clip_device_to_local = [
                        clip.device_to_local[0],
                        clip.device_to_local[1],
                        clip.device_to_local[2],
                        clip.device_to_local[3],
                    ];
                    self.clip_local_origin =
                        [clip.device_to_local[4], clip.device_to_local[5], 0.0, 0.0];
                    self
                }
            }
        )*
    };
}

impl_clippable_instance!(
    LinearGradientInstance,
    RadialGradientInstance,
    SweepGradientInstance,
    TextureInstance,
);

// =============================================================================
// Gradient instances (defined in `record/effects/`, re-exported here)
// =============================================================================

/// Linear gradient instance data for GPU instancing
///
/// See `crate::record::effects::LinearGradientInstance` for full
/// documentation.
pub(crate) use crate::record::effects::LinearGradientInstance;

impl LinearGradientInstance {
    /// Get wgpu vertex buffer layout for instance data
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        // Adjacent geometry pairs share a vec4, and count/offset share a uvec2.
        // This preserves the existing Rust byte layout while keeping the full
        // unit-quad + instance input within 13 attributes (locations 0..12).
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // linear parameter / radial center-radius / sweep center-angles
            4 => Float32x4, // corner radii
            5 => Uint32x2,  // stop count and offset
            6 => Float32x4, // clip bounds
            7 => Float32x4, // clip radii
            8 => Uint32x4,  // clip kind
            9 => Float32x4, // device-to-clip-local linear part
            10 => Float32x4, // clip-local translation
            11 => Float32x4, // local-to-device linear part
            12 => Float32x4, // local-to-device translation
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LinearGradientInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Radial gradient instance data for GPU instancing
pub(crate) use crate::record::effects::RadialGradientInstance;

impl RadialGradientInstance {
    /// Get wgpu vertex buffer layout for instance data
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        // Adjacent geometry pairs share a vec4, and count/offset share a uvec2.
        // This preserves the existing Rust byte layout while keeping the full
        // unit-quad + instance input within 13 attributes (quad0, instances2..13).
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // linear parameter / radial center-radius / sweep center-angles
            4 => Float32x4, // corner radii
            5 => Uint32x2,  // stop count and offset
            6 => Float32x4, // clip bounds
            7 => Float32x4, // clip radii
            8 => Uint32x4,  // clip kind
            9 => Float32x4, // device-to-clip-local linear part
            10 => Float32x4, // clip-local translation
            11 => Float32x4, // local-to-device linear part
            12 => Float32x4, // local-to-device translation
            13 => Float32x4, // focal centre, initial radius, inverse scale
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<RadialGradientInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

// =============================================================================
// Sweep Gradient Instances
// =============================================================================

/// Sweep gradient instance data for GPU instancing
pub(crate) use crate::record::effects::SweepGradientInstance;

impl SweepGradientInstance {
    /// Get wgpu vertex buffer layout for instance data
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        // Adjacent geometry pairs share a vec4, and count/offset share a uvec2.
        // This preserves the existing Rust byte layout while keeping the full
        // unit-quad + instance input within 13 attributes (locations 0..12).
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4, // bounds
            3 => Float32x4, // linear parameter / radial center-radius / sweep center-angles
            4 => Float32x4, // corner radii
            5 => Uint32x2,  // stop count and offset
            6 => Float32x4, // clip bounds
            7 => Float32x4, // clip radii
            8 => Uint32x4,  // clip kind
            9 => Float32x4, // device-to-clip-local linear part
            10 => Float32x4, // clip-local translation
            11 => Float32x4, // local-to-device linear part
            12 => Float32x4, // local-to-device translation
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SweepGradientInstance>() as wgpu::BufferAddress,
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
    /// Get wgpu vertex buffer layout for instance data
    #[must_use]
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            // Shadow bounds (location 2)
            2 => Float32x4,
            // Rect pos (location 3)
            3 => Float32x2,
            // Rect size (location 4)
            4 => Float32x2,
            // Corner radius + padding (location 5)
            5 => Float32x4,
            // Shadow offset (location 6)
            6 => Float32x2,
            // Blur sigma + padding (location 7)
            7 => Float32x2,
            // Shadow color (location 8)
            8 => Float32x4,
        ];

        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ShadowInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Ultra-compact 36-byte axis-aligned opaque rectangle for Early-Z pass
/// (4.44× smaller than `RectInstance`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactOpaqueRectInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) depth_z: f32,
}

impl CompactOpaqueRectInstance {
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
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

/// Compact 52-byte axis-aligned antialiased rounded/translucent rectangle for
/// Early-Z Pass 2 (3.7× smaller than `RectInstance`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactRoundedRectInstance {
    pub(crate) bounds: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) depth_z: f32,
}

impl CompactRoundedRectInstance {
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// Ultra-compact 32-byte uniform circle for Early-Z Pass 2
/// (4.5× smaller than `CircleInstance`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactCircleInstance {
    /// `[cx, cy, device_radius, depth_z]`
    pub(crate) center_radius_z: [f32; 4],
    pub(crate) color: [f32; 4],
}

impl CompactCircleInstance {
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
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

/// Ultra-compact 48-byte axis-aligned glyph for Early-Z pass
/// (3.33× smaller than `GlyphInstance`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CompactGlyphInstance {
    pub(crate) dst_rect: [f32; 4],
    pub(crate) atlas_z: [f32; 4],
    pub(crate) color: [f32; 4],
}

impl CompactGlyphInstance {
    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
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

    /// Add an instance to the batch
    ///
    /// Returns true if batch is full and should be flushed.
    #[must_use]
    pub(crate) fn add(&mut self, instance: T) -> bool {
        self.instances.push(instance);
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

    /// Clear the batch
    pub(crate) fn clear(&mut self) {
        self.instances.clear();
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
