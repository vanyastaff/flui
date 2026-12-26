//! Drop-shadow and inset-shadow parameters and their 128-byte GPU instance payload.

use bytemuck::{Pod, Zeroable};
use flui_painting::styling::Color;
use glam::Vec2;

/// Bit 0 of `ShadowInstance::flags_and_depth[0]`: a `DrawOp::BoxShadow` cast inside its box.
pub(crate) const SHADOW_FLAG_INSET: u32 = 1;

/// Bit 1 of `ShadowInstance::flags_and_depth[0]`: `n = 4` rounded superellipse silhouette.
pub(crate) const SHADOW_FLAG_SUPERELLIPSE: u32 = 2;

/// Bits 2..=3 of `ShadowInstance::flags_and_depth[0]`: `MaskFilter` `BlurStyle`
/// composition (`0` = Normal/shadow, `4` = Solid, `8` = Outer, `12` = Inner; ADR-0455 §2).
pub(crate) const SHADOW_FLAG_MASK_SOLID: u32 = 4;
pub(crate) const SHADOW_FLAG_MASK_OUTER: u32 = 8;
pub(crate) const SHADOW_FLAG_MASK_INNER: u32 = 12;

/// From this bit of `ShadowInstance::flags_and_depth[0]` up lies the entry of the segment's
/// `ClipTable` that cuts the shadow, 0 for none.
const SHADOW_CLIP_SHIFT: u32 = 8;

/// A shadow's displacement on the device, Gaussian blur sigma in its own space, and colour.
#[derive(Copy, Clone, Debug)]
pub(crate) struct ShadowParams {
    offset: Vec2,
    blur_sigma: f32,
    color: Color,
}

impl ShadowParams {
    /// A shadow offset by `offset` device pixels blurred by `blur_sigma` local units
    /// (clamped to `>= 0.0`; `NaN` becomes `0.0`) in `color`.
    #[must_use]
    pub(crate) fn new(offset: Vec2, blur_sigma: f32, color: Color) -> Self {
        Self {
            offset,
            blur_sigma: if blur_sigma.is_nan() {
                0.0
            } else {
                blur_sigma.max(0.0)
            },
            color,
        }
    }

    /// The shadow's offset in device pixels.
    #[must_use]
    pub(crate) fn offset(&self) -> Vec2 {
        self.offset
    }

    /// The Gaussian blur's standard deviation in local units, `>= 0.0`.
    #[must_use]
    pub(crate) fn blur_sigma(&self) -> f32 {
        self.blur_sigma
    }

    /// The shadow colour.
    #[must_use]
    pub(crate) fn color(&self) -> Color {
        self.color
    }
}

/// Per-instance GPU payload (`128` bytes) consumed by `shaders/effects/shadow.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct ShadowInstance {
    /// Expanded quad bounds `[x, y, width, height]` in device pixels.
    pub bounds: [f32; 4],
    /// Transformed center `[cx, cy]` of the outer silhouette in device pixels.
    pub outer_center: [f32; 2],
    /// Unscaled `[width, height]` of the outer silhouette in local coordinates.
    pub local_size: [f32; 2],
    /// Column-major 2x2 inverse linear CTM `[col0_x, col0_y, col1_x, col1_y]`.
    pub inv_linear: [f32; 4],
    /// Local X corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    pub outer_radii_x: [f32; 4],
    /// Local Y corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    pub outer_radii_y: [f32; 4],
    /// Inner lit cutout `[width, height]` in local coordinates (`[0, 0]` for drop shadows).
    pub inner_size: [f32; 2],
    /// Shadow displacement `[dx, dy]` in device pixels.
    pub shadow_offset: [f32; 2],
    /// `[local_blur_sigma, local_spread]`.
    pub blur_and_spread: [f32; 2],
    /// `[flags, depth]`: the `SHADOW_FLAG_*` bits and the shadow's entry of the clip table
    /// ([`Self::clip_id`]), then the early-Z depth as `f32` bits, zero outside an early-Z pass
    /// (ADR-0427 §3).
    pub flags_and_depth: [u32; 2],
    /// Shadow color in linear RGBA `[0, 1]`.
    pub shadow_color: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ShadowInstance>() == 128);

impl ShadowInstance {
    /// Create an affine-aware outer or inner shadow instance with 4 independent elliptical corners.
    #[expect(
        clippy::too_many_arguments,
        reason = "constructs the complete 128-byte GPU ShadowInstance from validated fields"
    )]
    #[must_use]
    pub(crate) fn with_affine(
        bounds: [f32; 4],
        outer_center: [f32; 2],
        local_size: [f32; 2],
        inv_linear: [f32; 4],
        outer_radii_x: [f32; 4],
        outer_radii_y: [f32; 4],
        inner_size: [f32; 2],
        spread_local: f32,
        flags: u32,
        params: &ShadowParams,
    ) -> Self {
        Self {
            bounds,
            outer_center,
            local_size,
            inv_linear,
            outer_radii_x,
            outer_radii_y,
            inner_size,
            shadow_offset: [params.offset().x, params.offset().y],
            blur_and_spread: [params.blur_sigma(), spread_local],
            flags_and_depth: [flags, 0],
            shadow_color: params.color().to_rgba_f32_array(),
        }
    }

    /// Attaches a segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        let flags = self.flags_and_depth[0] & ((1 << SHADOW_CLIP_SHIFT) - 1);
        self.flags_and_depth[0] = flags | (clip_id << SHADOW_CLIP_SHIFT);
        self
    }

    /// The segment `ClipTable` slot index (`0` = unclipped).
    #[must_use]
    pub(crate) const fn clip_id(&self) -> u32 {
        self.flags_and_depth[0] >> SHADOW_CLIP_SHIFT
    }
}
