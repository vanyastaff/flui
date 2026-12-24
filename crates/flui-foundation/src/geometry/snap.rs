//! From continuous coordinates to the device-pixel grid (ADR-0098 §6, ADR-0425 §1).
//!
//! An extent a host reads from its system and a bound go through these functions, so one rule
//! decides each everywhere:
//!
//! - [`snap`] rounds to the nearest integer with ties toward +∞, the rule Skia's
//!   `sk_float_round` uses. Ties toward +∞ keep a shape the same width wherever it lands:
//!   `[-0.5, 0.5)` and `[0.5, 1.5)` both snap to one pixel, where ties away from zero
//!   (`f64::round`) would make the first two pixels wide. [`snap_device`], [`device_extent`]
//!   and [`device_size`] keep its exact tie: an extent is one number, which no second
//!   expression reaches.
//! - [`snap_edges`] snaps a rectangle's edges, not its size, so rectangles that abut
//!   before snapping still abut after it.
//! - [`cover`] takes the floor of the minimum and the ceiling of the maximum: a scissor,
//!   damage, layer or blur bound never loses a partly covered pixel.
//! - [`resolve_stroke_width`] turns a border or stroke width into a whole number of device
//!   pixels without ever making a non-zero width disappear.
//!
//! A content edge does not go through them: it is reached by two expressions, and the engine
//! fits it in the rest frame of the transform it is drawn under, with a tie that reaches 1/512
//! of a pixel below a half (`fit` in `flui-engine`, which a pipeline reaches through
//! `GpuStateStack::fit_edges`).
//!
//! The functions work in whatever space their input is in; the caller converts to
//! raster-target coordinates first (ADR-0098 §6 "Where to snap").

use crate::geometry::{DeviceCoord, DevicePoint, DeviceRect, DeviceSize, Point, Rect, Size};

/// The ratio between device pixels and logical pixels.
///
/// Between [`Self::MIN`] and [`Self::MAX`] by construction: a zero, negative or non-finite
/// ratio would turn every conversion into zero, a mirror image or NaN, and one far outside the
/// range a screen can have turns a logical size into an infinite or vanishing one.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct DevicePixelRatio(f64);

/// A ratio is never NaN, so it equals itself.
impl Eq for DevicePixelRatio {}

impl DevicePixelRatio {
    /// One device pixel per logical pixel.
    pub const ONE: Self = Self(1.0);

    /// The smallest ratio: 1/32. A browser at its smallest zoom (25 %) on a screen of one
    /// device pixel per logical pixel shows 1/4; the bound leaves that an order of magnitude of
    /// room while a logical size over it stays finite (at most 32 times a device size).
    pub const MIN: Self = Self(1.0 / 32.0);

    /// The largest ratio: 32. The densest phone screens are 4 device pixels per logical pixel,
    /// and a browser at its largest zoom (500 %) on one is 20; past 32 a device size over it is
    /// a vanishing logical one. How fine a host draws a buffer is its own, lower, cap (the
    /// Wayland host's `BufferScale::MAX`): this is the range a ratio can be, not a drawing
    /// policy.
    pub const MAX: Self = Self(32.0);

    /// The ratio, or `None` when `ratio` is outside [`Self::MIN`]`..=`[`Self::MAX`] (zero,
    /// negative and not finite included). `const`, so a constant ratio is checked when it is
    /// compiled: `match DevicePixelRatio::try_new(2.0) { Some(ratio) => ratio, None => panic!(..) }`
    /// in a `const` item cannot fail at run time.
    #[must_use]
    pub const fn try_new(ratio: f64) -> Option<Self> {
        // NaN fails both comparisons.
        if ratio >= Self::MIN.0 && ratio <= Self::MAX.0 {
            Some(Self(ratio))
        } else {
            None
        }
    }

    /// Device pixels per logical pixel.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }

    /// `logical` in continuous device pixels, typed as [`DeviceCoord`].
    #[inline]
    #[must_use]
    pub fn to_device_px(self, logical: f64) -> DeviceCoord {
        DeviceCoord::from_raw(logical * self.0)
    }

    /// `device` in logical pixels from typed [`DeviceCoord`].
    #[inline]
    #[must_use]
    pub fn from_device_px(self, device: DeviceCoord) -> f64 {
        device.get() / self.0
    }

    /// `logical` in device pixels, unrounded.
    #[must_use]
    pub fn to_device(self, logical: f64) -> f64 {
        self.to_device_px(logical).get()
    }

    /// `device` in logical pixels.
    #[must_use]
    pub fn to_logical(self, device: f64) -> f64 {
        self.from_device_px(DeviceCoord::from_raw(device))
    }
}

impl Default for DevicePixelRatio {
    fn default() -> Self {
        Self::ONE
    }
}

/// `x` rounded to the nearest integer, ties toward +∞.
///
/// Computed from the distance to the floor, so the largest float below one half rounds to
/// 0 (`(x + 0.5).floor()` rounds it to 1). NaN stays NaN and infinities stay infinite.
#[must_use]
pub fn snap(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// `point` with each coordinate snapped.
#[must_use]
pub fn snap_point(point: Point) -> Point {
    Point::new(snap(point.x), snap(point.y))
}

/// `rect` with each edge snapped on its own, so abutting rectangles stay abutting.
#[must_use]
pub fn snap_edges(rect: Rect) -> Rect {
    Rect::from_ltrb(
        snap(rect.left()),
        snap(rect.top()),
        snap(rect.right()),
        snap(rect.bottom()),
    )
}

/// The smallest pixel-aligned rectangle containing `rect`: floor of the minimum, ceiling
/// of the maximum.
#[must_use]
pub fn cover(rect: Rect) -> Rect {
    Rect::from_ltrb(
        rect.left().floor(),
        rect.top().floor(),
        rect.right().ceil(),
        rect.bottom().ceil(),
    )
}

/// `x` on the continuous device lattice rounded to the nearest integer, ties toward +∞.
#[inline]
#[must_use]
pub fn snap_device(x: DeviceCoord) -> DeviceCoord {
    DeviceCoord::from_raw(snap(x.get()))
}

/// Smallest pixel-aligned device rectangle containing `rect` (floor min, ceil max).
#[inline]
#[must_use]
pub fn cover_device(rect: Rect<DeviceCoord>) -> Rect<DeviceCoord> {
    Rect::from_min_max(
        Point::new(rect.left().floor(), rect.top().floor()),
        Point::new(rect.right().ceil(), rect.bottom().ceil()),
    )
}

/// `value`, already whole, as an `i32`, saturating at the `i32` range (NaN becomes 0).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is whole and `as` saturates at the i32 range, which is the intent"
)]
fn to_i32(value: f64) -> i32 {
    value as i32
}

/// The device-pixel rectangle covering the logical `rect` at `ratio`.
#[must_use]
pub fn device_rect_covering(rect: Rect, ratio: DevicePixelRatio) -> DeviceRect {
    let device = cover_device(Rect::from_min_max(
        Point::new(
            ratio.to_device_px(rect.left()),
            ratio.to_device_px(rect.top()),
        ),
        Point::new(
            ratio.to_device_px(rect.right()),
            ratio.to_device_px(rect.bottom()),
        ),
    ));
    DeviceRect::from_min_max(
        DevicePoint::new(to_i32(device.left().get()), to_i32(device.top().get())),
        DevicePoint::new(to_i32(device.right().get()), to_i32(device.bottom().get())),
    )
}

/// A logical side of a surface at `ratio` in whole device pixels: snapped, and at least one
/// pixel, so a side that is some size is never none; `None` for a side that is not finite or
/// not positive. A side past what `u32` holds saturates; a host bounds it further by the
/// largest surface it gives a window.
#[must_use]
pub fn device_extent(logical: f64, ratio: DevicePixelRatio) -> Option<u32> {
    if !(logical.is_finite() && logical > 0.0) {
        return None;
    }
    // `max` holds a sliver at a pixel. A logical side near `f64::MAX` at a large ratio is
    // infinite here, and the cast below saturates it at `u32::MAX`, the intent.
    let pixels = snap_device(ratio.to_device_px(logical)).get().max(1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive and whole; `as` saturates at u32::MAX, which is the intent"
    )]
    let pixels = pixels as u32;
    Some(pixels)
}

/// The device-pixel size of a logical `size` at `ratio`: each extent snapped, never
/// negative.
#[must_use]
pub fn device_size(size: Size, ratio: DevicePixelRatio) -> DeviceSize {
    let extent = |logical: f64| to_i32(snap_device(ratio.to_device_px(logical)).get().max(0.0));
    DeviceSize::new(extent(size.width), extent(size.height))
}

/// A width that is a whole number of device pixels at the ratio it was resolved for, in
/// logical pixels (ADR-0425 §5).
///
/// Only [`resolve_stroke_width`] makes one. Its value times the ratio is at least the whole
/// number of device pixels it stands for, never a last bit below it, so the engine never takes
/// a band of one device pixel for a thinner one.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct StrokeWidth(f64);

impl StrokeWidth {
    /// No width: what a side that paints nothing resolves to.
    pub const ZERO: Self = Self(0.0);

    /// The width in logical pixels.
    #[inline]
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

/// A border or stroke width resolved to whole device pixels at `ratio`, each from the one
/// expression `ratio × width` (ADR-0425 §5).
///
/// A width in `(0, 1]` device pixel becomes one device pixel and anything wider takes the
/// floor, so a non-zero width never disappears and a border never straddles a pixel it only
/// partly covers. Zero is a hairline: one device pixel. A negative or non-finite width is
/// treated as zero.
#[must_use]
pub fn resolve_stroke_width(width: f64, ratio: DevicePixelRatio) -> StrokeWidth {
    let device = ratio.to_device_px(width);
    let whole = if !device.is_finite() || device.get() <= 1.0 {
        1.0
    } else {
        device.floor().get()
    };
    let logical = ratio.from_device_px(DeviceCoord::from_raw(whole));
    // `whole / ratio × ratio` can land a last bit below `whole` (3 / 1.4 × 1.4 does), which
    // the engine reads as a band thinner than its pixels.
    if logical * ratio.get() < whole {
        StrokeWidth(logical.next_up())
    } else {
        StrokeWidth(logical)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap_rounds_half_way_toward_positive_infinity() {
        for (x, expected) in [
            (0.5, 1.0),
            (1.5, 2.0),
            (2.5, 3.0),
            (-0.5, 0.0),
            (-1.5, -1.0),
            (-2.5, -2.0),
        ] {
            assert_eq!(snap(x), expected, "snap({x})");
        }
    }

    /// Snapping edges, not sizes: two rectangles sharing an edge share it after snapping.
    fn abutting_rectangles_stay_abutting() {
        let a = snap_edges(Rect::from_ltrb(0.3, 0.0, 10.4, 1.0));
        let b = snap_edges(Rect::from_ltrb(10.4, 0.0, 20.6, 1.0));
        assert_eq!(a.right(), b.left());
    }

    fn cover_never_loses_a_partly_covered_pixel() {
        let rect = cover(Rect::from_ltrb(-0.2, 0.7, 3.1, 4.0));
        assert_eq!(rect, Rect::from_ltrb(-1.0, 0.0, 4.0, 4.0));
    }

    #[test]
    fn snap_contract() {
        crate::test_cases::run_cases(&[
            (
                "snap rounds half way toward positive infinity",
                snap_rounds_half_way_toward_positive_infinity,
            ),
            (
                "abutting rectangles stay abutting",
                abutting_rectangles_stay_abutting,
            ),
            (
                "cover never loses a partly covered pixel",
                cover_never_loses_a_partly_covered_pixel,
            ),
        ]);
    }
}
