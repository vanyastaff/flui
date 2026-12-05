//! Strict type-safe coordinate spaces for GPU recording, layout, and passes.
//!
//! At the framework boundary (`flui-foundation`), logical coordinates are `f64`,
//! continuous device coordinates are [`DeviceF64`], and integer grid coordinates
//! are `i32` (`DevicePoint`, `DeviceRect`). Inside `flui-engine`, narrowing to
//! GPU `f32`/`u32` preserves space separation through zero-cost `#[repr(transparent)]`
//! `bytemuck::Pod` newtypes so logical pixels, physical target pixels, integer
//! texels, normalized `[0, 1]` UVs, and `[-1, 1]` NDC coordinates cannot be
//! mixed without an explicit space transition.
//!
//! ```compile_fail
//! use flui_engine::coords::{LogicalPx, PhysicalPx};
//!
//! let _ = LogicalPx::new(8.0) + PhysicalPx::new(16.0);
//! ```
//!
//! ```compile_fail
//! use flui_engine::coords::{Uv, Ndc};
//!
//! let _ = Uv::new(0.5) + Ndc::new(0.0);
//! ```

use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};

use bytemuck::{Pod, Zeroable};
use flui_foundation::geometry::{DeviceF64, DeviceRect, Point, Rect, snap};

/// Logical pixel coordinate narrowed to GPU single precision (`f32`).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct LogicalPx(pub f32);

impl LogicalPx {
    /// Zero logical pixels.
    pub const ZERO: Self = Self(0.0);

    /// Wraps a raw `f32` logical coordinate.
    #[inline]
    #[must_use]
    pub const fn new(value: f32) -> Self {
        Self(value)
    }

    /// Narrows a framework `f64` logical coordinate to `f32`.
    #[inline]
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "intentional f64 -> f32 GPU boundary narrowing (ADR-0098 §2)"
    )]
    pub const fn from_f64(value: f64) -> Self {
        Self(value as f32)
    }

    /// Returns the raw `f32` value.
    #[inline]
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }

    /// Scales logical pixels into physical raster pixels by `scale` (`dpr`).
    #[inline]
    #[must_use]
    pub fn scale_to_physical(self, scale: f32) -> PhysicalPx {
        PhysicalPx(self.0 * scale)
    }
}

impl Add for LogicalPx {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0 + rhs.0)
    }
}

impl Sub for LogicalPx {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0 - rhs.0)
    }
}

impl Neg for LogicalPx {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self::Output {
        Self(-self.0)
    }
}

impl Mul<f32> for LogicalPx {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self::Output {
        Self(self.0 * rhs)
    }
}

/// Continuous physical pixel coordinate on a GPU render target (`f32`).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct PhysicalPx(pub f32);

impl PhysicalPx {
    /// Zero physical pixels.
    pub const ZERO: Self = Self(0.0);

    /// Wraps a raw `f32` physical pixel coordinate.
    #[inline]
    #[must_use]
    pub const fn new(value: f32) -> Self {
        Self(value)
    }

    /// Narrows a continuous [`DeviceF64`] coordinate to GPU `f32`.
    #[inline]
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "intentional DeviceF64 -> PhysicalPx narrowing at GPU pack boundary"
    )]
    pub const fn from_device_f64(value: DeviceF64) -> Self {
        Self(value.get() as f32)
    }

    /// Returns the raw `f32` coordinate.
    #[inline]
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }

    /// Snaps to the nearest whole physical pixel using ties toward `+infinity` (ADR-0098 §6).
    #[inline]
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "snapped f64 value converts back to f32 physical coordinate"
    )]
    pub fn snap(self) -> Self {
        Self(snap(f64::from(self.0)) as f32)
    }

    /// Maps horizontal physical coordinate `[0, width]` to NDC `[-1, 1]`.
    #[inline]
    #[must_use]
    pub fn to_ndc_x(self, width: Texel) -> Ndc {
        let w = (width.0.max(1)) as f32;
        Ndc((self.0 / w) * 2.0 - 1.0)
    }

    /// Maps vertical physical coordinate `[0, height]` (top-down) to WebGPU NDC `[1, -1]`.
    #[inline]
    #[must_use]
    pub fn to_ndc_y(self, height: Texel) -> Ndc {
        let h = (height.0.max(1)) as f32;
        Ndc(1.0 - (self.0 / h) * 2.0)
    }
}

impl Add for PhysicalPx {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0 + rhs.0)
    }
}

impl AddAssign for PhysicalPx {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.0 += rhs.0;
    }
}

impl Sub for PhysicalPx {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0 - rhs.0)
    }
}

impl SubAssign for PhysicalPx {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.0 -= rhs.0;
    }
}

impl Neg for PhysicalPx {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self::Output {
        Self(-self.0)
    }
}

impl Mul<f32> for PhysicalPx {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self::Output {
        Self(self.0 * rhs)
    }
}

/// Signed integer pixel coordinate on the discrete raster lattice (`i32`).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
pub struct DevicePx(pub i32);

impl DevicePx {
    /// Zero device pixels.
    pub const ZERO: Self = Self(0);

    /// Wraps a discrete integer pixel coordinate.
    #[inline]
    #[must_use]
    pub const fn new(value: i32) -> Self {
        Self(value)
    }

    /// Returns the raw `i32` coordinate.
    #[inline]
    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }
}

impl Add for DevicePx {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0.saturating_add(rhs.0))
    }
}

impl Sub for DevicePx {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0.saturating_sub(rhs.0))
    }
}

/// Unsigned texel coordinate or dimension inside a GPU texture/atlas (`u32`).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
pub struct Texel(pub u32);

impl Texel {
    /// Zero texels.
    pub const ZERO: Self = Self(0);

    /// Wraps a raw `u32` texel index or count.
    #[inline]
    #[must_use]
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// Returns the raw `u32` texel count.
    #[inline]
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Normalizes a texel boundary onto `[0.0, 1.0]` UV space for texture `extent`.
    #[inline]
    #[must_use]
    pub fn to_uv(self, extent: Self) -> Uv {
        if extent.0 == 0 {
            Uv::ZERO
        } else {
            Uv(self.0 as f32 / extent.0 as f32)
        }
    }
}

impl Add for Texel {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0.saturating_add(rhs.0))
    }
}

impl Sub for Texel {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0.saturating_sub(rhs.0))
    }
}

/// Normalized `[0.0, 1.0]` texture sampling coordinate (`f32`).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct Uv(pub f32);

impl Uv {
    /// Origin UV `0.0`.
    pub const ZERO: Self = Self(0.0);
    /// Unit UV `1.0`.
    pub const ONE: Self = Self(1.0);

    /// Wraps a normalized UV coordinate.
    #[inline]
    #[must_use]
    pub const fn new(value: f32) -> Self {
        Self(value)
    }

    /// Returns the raw `f32` UV coordinate.
    #[inline]
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// Normalized Device Coordinate (`[-1.0, 1.0]` in XY, `[0.0, 1.0]` in Z).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct Ndc(pub f32);

impl Ndc {
    /// Center `0.0` in NDC.
    pub const ZERO: Self = Self(0.0);
    /// Minimum `-1.0` in NDC.
    pub const NEG_ONE: Self = Self(-1.0);
    /// Maximum `+1.0` in NDC.
    pub const ONE: Self = Self(1.0);

    /// Wraps a raw NDC coordinate.
    #[inline]
    #[must_use]
    pub const fn new(value: f32) -> Self {
        Self(value)
    }

    /// Returns the raw `f32` NDC value.
    #[inline]
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// Two-dimensional texture or attachment extent in texels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
pub struct TexelExtent {
    /// Width in texels.
    pub width: Texel,
    /// Height in texels.
    pub height: Texel,
}

impl TexelExtent {
    /// Constructs a texel extent from raw `(width, height)`.
    #[inline]
    #[must_use]
    pub const fn from_u32(width: u32, height: u32) -> Self {
        Self {
            width: Texel(width),
            height: Texel(height),
        }
    }

    /// Constructs a positive texel extent, returning `None` if either side is zero.
    #[inline]
    #[must_use]
    pub const fn try_non_zero(width: u32, height: u32) -> Option<Self> {
        if width > 0 && height > 0 {
            Some(Self::from_u32(width, height))
        } else {
            None
        }
    }

    /// Converts to a `(u32, u32)` pair for `wgpu` descriptors.
    #[inline]
    #[must_use]
    pub const fn as_tuple(self) -> (u32, u32) {
        (self.width.0, self.height.0)
    }

    /// Total texel count (`width * height`), checked for overflow.
    #[inline]
    #[must_use]
    pub fn area_texels(self) -> Option<usize> {
        (self.width.0 as usize).checked_mul(self.height.0 as usize)
    }
}

/// 2D point in physical target pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct PhysicalPoint {
    /// Horizontal physical coordinate.
    pub x: PhysicalPx,
    /// Vertical physical coordinate.
    pub y: PhysicalPx,
}

impl PhysicalPoint {
    /// Creates a physical point from `f32` coordinates.
    #[inline]
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self {
            x: PhysicalPx(x),
            y: PhysicalPx(y),
        }
    }

    /// Converts from a continuous `Point<DeviceF64>`.
    #[inline]
    #[must_use]
    pub const fn from_device_point(point: Point<DeviceF64>) -> Self {
        Self {
            x: PhysicalPx::from_device_f64(point.x),
            y: PhysicalPx::from_device_f64(point.y),
        }
    }
}

/// Axis-aligned rectangle in physical target pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct PhysicalRect {
    /// Minimum X in physical pixels.
    pub left: PhysicalPx,
    /// Minimum Y in physical pixels.
    pub top: PhysicalPx,
    /// Maximum X in physical pixels.
    pub right: PhysicalPx,
    /// Maximum Y in physical pixels.
    pub bottom: PhysicalPx,
}

impl PhysicalRect {
    /// Creates a physical rectangle from `[left, top, right, bottom]`.
    #[inline]
    #[must_use]
    pub const fn from_ltrb(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left: PhysicalPx(left),
            top: PhysicalPx(top),
            right: PhysicalPx(right),
            bottom: PhysicalPx(bottom),
        }
    }

    /// Converts from a continuous `Rect<DeviceF64>`.
    #[inline]
    #[must_use]
    pub fn from_device_rect(rect: Rect<DeviceF64>) -> Self {
        Self {
            left: PhysicalPx::from_device_f64(rect.left()),
            top: PhysicalPx::from_device_f64(rect.top()),
            right: PhysicalPx::from_device_f64(rect.right()),
            bottom: PhysicalPx::from_device_f64(rect.bottom()),
        }
    }

    /// Snaps each edge independently to whole physical pixels (ADR-0098 §6).
    #[inline]
    #[must_use]
    pub fn snap_edges(self) -> Self {
        Self {
            left: self.left.snap(),
            top: self.top.snap(),
            right: self.right.snap(),
            bottom: self.bottom.snap(),
        }
    }

    /// Covers all touched integer device pixels (`floor` min, `ceil` max).
    #[inline]
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "saturates whole physical bounds into i32 DeviceRect"
    )]
    pub fn cover_device_rect(self) -> DeviceRect {
        DeviceRect::from_min_max(
            Point::new(self.left.0.floor() as i32, self.top.0.floor() as i32),
            Point::new(self.right.0.ceil() as i32, self.bottom.0.ceil() as i32),
        )
    }

    /// Returns `[x, y, width, height]` in physical pixels for GPU instance packing.
    #[inline]
    #[must_use]
    pub fn to_xywh_array(self) -> [f32; 4] {
        [
            self.left.0,
            self.top.0,
            (self.right.0 - self.left.0).max(0.0),
            (self.bottom.0 - self.top.0).max(0.0),
        ]
    }
}

/// Normalized `[u_min, v_min, u_max, v_max]` UV sub-rectangle inside a texture.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct UvRect {
    /// Left UV coordinate.
    pub u_min: Uv,
    /// Top UV coordinate.
    pub v_min: Uv,
    /// Right UV coordinate.
    pub u_max: Uv,
    /// Bottom UV coordinate.
    pub v_max: Uv,
}

impl UvRect {
    /// Full `[0, 0, 1, 1]` UV unit square.
    pub const FULL: Self = Self {
        u_min: Uv::ZERO,
        v_min: Uv::ZERO,
        u_max: Uv::ONE,
        v_max: Uv::ONE,
    };

    /// Computes normalized UV bounds from texel coordinates inside `atlas`.
    #[inline]
    #[must_use]
    pub fn from_texels(x: Texel, y: Texel, size: TexelExtent, atlas: TexelExtent) -> Self {
        Self {
            u_min: x.to_uv(atlas.width),
            v_min: y.to_uv(atlas.height),
            u_max: (x + size.width).to_uv(atlas.width),
            v_max: (y + size.height).to_uv(atlas.height),
        }
    }

    /// Returns `[u_min, v_min, u_max, v_max]` as raw `f32`s for GPU instances.
    #[inline]
    #[must_use]
    pub const fn to_array(self) -> [f32; 4] {
        [self.u_min.0, self.v_min.0, self.u_max.0, self.v_max.0]
    }
}

/// 2D point in Normalized Device Coordinates (`[-1, 1]^2`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Pod, Zeroable)]
pub struct NdcPoint2 {
    /// Horizontal NDC coordinate.
    pub x: Ndc,
    /// Vertical NDC coordinate.
    pub y: Ndc,
}

impl NdcPoint2 {
    /// Creates an NDC 2D point.
    #[inline]
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self {
            x: Ndc(x),
            y: Ndc(y),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_rect_snaps_abutting_edges_without_seam() {
        let top = PhysicalRect::from_ltrb(0.0, 0.0, 16.0, 7.75).snap_edges();
        let bottom = PhysicalRect::from_ltrb(0.0, 7.75, 16.0, 16.0).snap_edges();
        assert_eq!(top.bottom, PhysicalPx::new(8.0));
        assert_eq!(bottom.top, PhysicalPx::new(8.0));
        assert_eq!(top.bottom, bottom.top);
    }

    #[test]
    fn texel_to_uv_and_physical_to_ndc_keep_spaces_explicit() {
        let extent = TexelExtent::from_u32(200, 100);
        let uv = UvRect::from_texels(
            Texel::new(50),
            Texel::new(25),
            TexelExtent::from_u32(100, 50),
            extent,
        );
        assert_eq!(uv.to_array(), [0.25, 0.25, 0.75, 0.75]);

        let center_x = PhysicalPx::new(100.0).to_ndc_x(extent.width);
        let center_y = PhysicalPx::new(50.0).to_ndc_y(extent.height);
        assert_eq!(center_x, Ndc::ZERO);
        assert_eq!(center_y, Ndc::ZERO);
    }
}
