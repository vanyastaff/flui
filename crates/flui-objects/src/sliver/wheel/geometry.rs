//! [`WheelGeometry`]: where each slot of a wheel stands at a scroll offset. Pure arithmetic along the
//! scroll axis ("main") and across it ("cross"); the sliver that draws the items and whatever moves the
//! wheel between them read the same value.

use std::f64::consts::FRAC_PI_2;
use std::num::NonZeroUsize;
use std::ops::Range;

use super::parameters::{WheelItemExtent, WheelShape};

/// A [`WheelShape`] over one viewport, with items of one extent.
///
/// Slot `i` rests at the viewport's centre at the scroll offset `i · item extent`. An offset is a
/// logical pixel count from the first slot's rest; one that is not finite names no pose.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct WheelGeometry {
    item_extent: f64,
    viewport: f64,
    cross: f64,
    /// The scale at the centre.
    magnification: f64,
    /// Where across the axis an item keeps its place under its scale.
    cross_origin: f64,
    /// Radians round the cylinder for a logical pixel of the flat list.
    angle_per_pixel: f64,
    /// How far from the centre, on the flat list, an item can stand and be in sight.
    reach: f64,
    radius: f64,
    /// The authored perspective, at most the greatest that keeps the denominator of every projected
    /// point at one half or more (ADR-0544 §2.4).
    perspective: f64,
}

/// Where an item is drawn: its place and its scale along each axis. Without a magnifier the one at
/// the centre is drawn at its own size.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct WheelPose {
    /// The item's leading edge along the scroll axis, from the viewport's.
    pub main: f64,
    /// Its extent along the scroll axis over the one it is laid out at.
    pub main_scale: f64,
    /// Its leading edge across the scroll axis, from the viewport's.
    pub cross: f64,
    /// Its extent across the scroll axis over the one it is laid out at.
    pub cross_scale: f64,
    /// How far it stands from the centre, in items; negative before it.
    pub distance: f64,
}

impl WheelGeometry {
    /// `shape` over a viewport of `viewport` along the scroll axis and `cross` across it, in logical
    /// pixels. `None` when the first is not finite and above zero, or the second not finite and at
    /// least zero.
    #[must_use]
    pub fn try_new(
        shape: &WheelShape,
        item_extent: WheelItemExtent,
        viewport: f64,
        cross: f64,
    ) -> Option<Self> {
        if !(viewport.is_finite() && viewport > 0.0 && cross.is_finite() && cross >= 0.0) {
            return None;
        }
        let item_extent = item_extent.get();
        let diameter_ratio = shape.diameter_ratio.get();
        let squeeze = shape.squeeze.get();
        let magnification = shape.magnification.get();
        let radius = viewport * diameter_ratio / 2.0;
        let widest_angle = (1.0 / diameter_ratio).min(1.0).asin();
        // Half of the longest item. The denominator of a projected point is least on its circle:
        // `1 - perspective * (hypot(radius, half) - radius)`, the difference written as a quotient
        // since the two are close for a small item.
        let half = magnification.max(1.0) * item_extent / 2.0;
        let rises = half * (half / (radius.hypot(half) + radius));
        let perspective = shape.perspective.get().min(0.5 / rises);
        let angle_per_pixel = 2.0 * widest_angle / (viewport * squeeze);
        let widest_in_sight = angle_in_sight(radius, perspective, half, viewport / 2.0);
        Some(Self {
            item_extent,
            viewport,
            cross,
            magnification,
            cross_origin: cross * (0.5 - shape.off_axis_fraction.get()),
            angle_per_pixel,
            reach: widest_in_sight / angle_per_pixel,
            radius,
            perspective,
        })
    }

    /// The extent every item is laid out at along the scroll axis.
    #[must_use]
    pub const fn item_extent(&self) -> f64 {
        self.item_extent
    }

    /// The offset at which `slot` rests at the centre.
    #[must_use]
    pub fn offset_of(&self, slot: usize) -> f64 {
        slot as f64 * self.item_extent
    }

    /// The slot whose rest is nearest to `offset`, one of `slots`.
    #[must_use]
    pub fn slot_at(&self, offset: f64, slots: NonZeroUsize) -> usize {
        slot_from((offset / self.item_extent).round(), slots.get() - 1)
    }

    /// `offset`, or the rest of the nearest slot when it is at most `tolerance` away.
    ///
    /// A viewport lays out at a whole device pixel, so a wheel whose item extent is not one rests a
    /// hair off its item: without this the item at the centre would stand under a scale.
    #[must_use]
    pub fn settled(&self, offset: f64, tolerance: f64) -> f64 {
        let rest = (offset / self.item_extent).round() * self.item_extent;
        if (offset - rest).abs() <= tolerance {
            rest
        } else {
            offset
        }
    }

    /// The slots in sight at `offset`, of `slots`: those that have a pose which reaches into the
    /// viewport. They are what a wheel builds and lays out.
    #[must_use]
    pub fn window(&self, offset: f64, slots: usize) -> Range<usize> {
        if !offset.is_finite() {
            return 0..0;
        }
        // One slot more on each side: a magnifier below 1 draws the others in by up to half an item.
        let first = ((offset - self.reach) / self.item_extent).ceil() - 1.0;
        let end = ((offset + self.reach) / self.item_extent).floor() + 2.0;
        let mut window = slot_from(first, slots)..slot_from(end, slots);
        while !window.is_empty() && !self.is_in_sight(window.start, offset) {
            window.start += 1;
        }
        while !window.is_empty() && !self.is_in_sight(window.end - 1, offset) {
            window.end -= 1;
        }
        window
    }

    fn is_in_sight(&self, slot: usize, offset: f64) -> bool {
        self.pose(slot, offset).is_some_and(|pose| {
            pose.main < self.viewport && pose.main + pose.main_scale * self.item_extent > 0.0
        })
    }

    /// Whether the item in `slot` stands inside the viewport from edge to edge at `offset`, to
    /// half a pixel.
    #[must_use]
    pub fn shows_whole(&self, slot: usize, offset: f64) -> bool {
        self.pose(slot, offset).is_some_and(|pose| {
            pose.main >= -0.5
                && pose.main + pose.main_scale * self.item_extent <= self.viewport + 0.5
        })
    }

    /// Where the item in `slot` is drawn at `offset`, or `None` when it is turned out of sight.
    #[must_use]
    pub fn pose(&self, slot: usize, offset: f64) -> Option<WheelPose> {
        let distance = self.distance(slot, offset);
        // The item's edges on the flat list, stretched by the magnifier, in items.
        let (near, far) = (
            self.magnified(distance - 0.5),
            self.magnified(distance + 0.5),
        );
        let angle = f64::midpoint(near, far) * self.item_extent * self.angle_per_pixel;
        if angle.is_nan() || angle.abs() >= FRAC_PI_2 {
            return None;
        }
        let half = (far - near) * self.item_extent / 2.0;
        let (sin, cos) = angle.sin_cos();
        let depth = self.perspective * self.radius * (1.0 - cos);
        // A point of the item's plane `along` from its centre, seen from the front.
        let project = |along: f64| {
            (self.radius * sin + along * cos) / (1.0 + depth + self.perspective * along * sin)
        };
        let (leading, trailing) = (project(-half), project(half));
        // The far edge no farther than the near one: the item shows its back.
        if trailing <= leading {
            return None;
        }
        let cross_scale = (far - near) / (1.0 + depth);
        Some(WheelPose {
            main: self.viewport / 2.0 + leading,
            main_scale: (trailing - leading) / self.item_extent,
            cross: self.cross_origin * (1.0 - cross_scale),
            cross_scale,
            distance,
        })
    }

    /// The leading edge of the item in `slot` along the scroll axis on a flat list, from the
    /// viewport's: where a child out of sight is placed, so that its rectangle is finite.
    #[must_use]
    pub fn flat(&self, slot: usize, offset: f64) -> f64 {
        self.viewport / 2.0 + (self.distance(slot, offset) - 0.5) * self.item_extent
    }

    /// The viewport's extent across the scroll axis.
    #[must_use]
    pub const fn cross_extent(&self) -> f64 {
        self.cross
    }

    /// How far `slot` stands from the centre, in items. The difference is taken in pixels, where the
    /// rest of a slot far into a long run is as exact as the offset is.
    pub(super) fn distance(&self, slot: usize, offset: f64) -> f64 {
        (self.offset_of(slot) - offset) / self.item_extent
    }

    /// Where a point `at` items from the centre of the flat list stands under the magnifier: the item
    /// at the centre takes `magnification` items and pushes the others apart by the difference.
    fn magnified(&self, at: f64) -> f64 {
        if at.abs() <= 0.5 {
            self.magnification * at
        } else {
            at + 0.5_f64.copysign(at) * (self.magnification - 1.0)
        }
    }
}

/// `at` as a slot of `0..=last`; one that is not a number is the first.
fn slot_from(at: f64, last: usize) -> usize {
    // A cast saturates at both ends and takes NaN to 0.
    (at as usize).min(last)
}

/// How far round the cylinder an item's centre can stand and be in sight: where the near edge, `half`
/// from the centre, is projected onto the viewport's edge, `edge` from its middle, or where the item
/// is turned out of sight before that.
fn angle_in_sight(radius: f64, perspective: f64, half: f64, edge: f64) -> f64 {
    let p = perspective * radius;
    // Past this angle an item shows its back.
    let horizon = (p / (1.0 + p)).acos();
    // The near edge is projected to
    // `(radius sin a - half cos a) / (1 + p (1 - cos a) - perspective half sin a)`, which is `edge`
    // where `sine sin a + cosine cos a = edge (1 + p)`.
    let sine = radius + edge * perspective * half;
    let cosine = edge * p - half;
    let across = edge * (1.0 + p) / sine.hypot(cosine);
    if across < 1.0 {
        (sine.atan2(cosine) - across.acos()).min(horizon)
    } else {
        horizon
    }
}
