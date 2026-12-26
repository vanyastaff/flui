//! What of a 3D card's picture its offscreen holds, and how densely
//! (ADR-0543): the part of the card the camera shows, with at least a texel
//! for each device pixel it is shown at.

use flui_foundation::geometry::Matrix4;
use flui_layer::Motion;
use flui_painting::scene3d::CardScene3d;
use glam::{DVec2, DVec3, Vec2Swizzles as _};

use super::{
    homography::{Polygon, clip},
    spatial::camera_aspect,
};

/// The steps a density takes between a scale and its double: the least of them
/// that is enough fills under 1.19 times the texels a side needs.
const STEPS_AN_OCTAVE: f64 = 4.0;

/// How far from the scene's own scale an axis may be shown and still have it.
const SAME_SCALE: f64 = 0.01;

/// The texels a window's edges lie on multiples of, or at the card's own edge.
const EDGE_STEP: f64 = 64.0;

/// The room on a side for the whole card's rounding, for a texel of filtering
/// past each edge and for the rounding of both to [`EDGE_STEP`].
const EDGE_ROOM: f64 = 2.0 * (EDGE_STEP + 1.0) + 1.0;

/// The most texels the shown part has for one device pixel of the scene's box,
/// unless the scene's own scale gives it more.
const TEXELS_A_PIXEL: f64 = 4.0;

/// The most texels a whole card has on a side at its density: up to here the
/// quad's `f32` coordinates tell a hundredth of a texel.
const MAX_CARD_TEXELS: f64 = 65_536.0;

/// The most a unit of a card that lies along the device's axes leans off them for
/// each of its length: the rounding of an `f64` product, not a turn.
const UPRIGHT_SLOPE: f64 = 1e-6;

/// The scene's box, as its cards are seen in it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CardView {
    /// From the scene's world to clip space.
    pub(crate) clip_from_world: Matrix4,
    /// The box's size in device pixels.
    pub(crate) px: DVec2,
    /// The device pixels a logical unit of the box covers.
    pub(crate) scale: f64,
}

impl CardView {
    /// `group` seen in a box of `logical` units drawn at `px` device pixels.
    pub(crate) fn of(group: &CardScene3d, logical: (f64, f64), px: (u32, u32)) -> Self {
        let (width, height) = logical;
        let aspect = camera_aspect(logical, px);
        let px = DVec2::new(f64::from(px.0), f64::from(px.1));
        Self {
            clip_from_world: group
                .effective_camera(height.max(1.0))
                .view_projection_matrix(aspect),
            px,
            scale: (px.element_product() / (width * height)).sqrt(),
        }
    }
}

/// The function of a card's point whose value, over the square of the point's
/// depth `w`, is how fast the clip coordinate `clip` over `w` changes along the
/// card's `axis`.
fn along(clip: DVec3, w: DVec3, axis: usize) -> DVec3 {
    w * clip[axis] - clip * w[axis]
}

/// The most device pixels a unit covers along an edge, from `unit`, its image
/// at the edge's two ends times the square of the `depth` there.
///
/// Both are linear along the edge, `a + b·t` and `c + d·t`, so the length
/// `|a + b·t| / (c + d·t)²` peaks at an end or where its derivative is zero:
/// `-d·b²·t² + (c·b² - 3d·ab)·t + (c·ab - 2d·a²) = 0`.
fn longest(unit: [DVec2; 2], depth: [f64; 2]) -> f64 {
    let (a, b) = (unit[0], unit[1] - unit[0]);
    let (c, d) = (depth[0], depth[1] - depth[0]);
    let square = -d * b.length_squared();
    let linear = c * b.length_squared() - 3.0 * d * a.dot(b);
    let constant = c * a.dot(b) - 2.0 * d * a.length_squared();
    let root = (linear * linear - 4.0 * square * constant).max(0.0).sqrt();
    // The form that loses no digits to a difference of near equals.
    let sum = -(linear + root.copysign(linear)) / 2.0;
    [0.0, 1.0, sum / square, constant / sum]
        .into_iter()
        .filter(|t| (0.0..=1.0).contains(t))
        .map(|t| (a + b * t).length() / (c + d * t).powi(2))
        .fold(0.0, f64::max)
}

/// The part of a card a view shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShownPart {
    /// Its corners nearest to and farthest from the card's own top left, in
    /// the card's logical units.
    min: DVec2,
    max: DVec2,
    /// The most device pixels a unit along each of the card's axes covers.
    density: DVec2,
    /// Whether the card's axes lie along the device's, neither turned nor mirrored.
    upright: bool,
}

impl ShownPart {
    /// What `view` shows of a card of `size` logical units placed by
    /// `transform`, or `None` when it shows none of it.
    ///
    /// The card is cut by the planes the rasteriser cuts it by, before any
    /// divide, so a point at or behind the camera reaches no arithmetic.
    pub(crate) fn of(size: DVec2, transform: &Matrix4, view: &CardView) -> Option<Self> {
        let to_clip = (view.clip_from_world * *transform).m;
        // A clip coordinate of the card's point `(u, v, 1)`, counted from its
        // top left with y down; the transform counts from its centre with y up.
        let row = |r: usize| {
            let (across, down) = (to_clip[r], -to_clip[4 + r]);
            DVec3::new(
                across,
                down,
                to_clip[12 + r] - f64::midpoint(across * size.x, down * size.y),
            )
        };
        let [x, y, z, w] = [0, 1, 2, 3].map(row);
        let mut shown: Polygon = [
            DVec3::new(0.0, 0.0, 1.0),
            DVec3::new(size.x, 0.0, 1.0),
            DVec3::new(size.x, size.y, 1.0),
            DVec3::new(0.0, size.y, 1.0),
        ]
        .into_iter()
        .collect();
        for plane in [z, w - z, w + x, w - x, w + y, w - y] {
            shown = clip(&shown, |point| plane.dot(point));
        }
        let mut part = Self {
            min: DVec2::INFINITY,
            max: DVec2::NEG_INFINITY,
            density: DVec2::ZERO,
            upright: true,
        };
        for (index, &corner) in shown.iter().enumerate() {
            part.min = part.min.min(corner.truncate());
            part.max = part.max.max(corner.truncate());
            let next = shown[(index + 1) % shown.len()];
            let depth = [w.dot(corner), w.dot(next)];
            for axis in 0..2 {
                let (along_x, along_y) = (along(x, w, axis), along(y, w, axis));
                let at = |point: DVec3| {
                    DVec2::new(along_x.dot(point), along_y.dot(point)) * view.px / 2.0
                };
                let unit = [at(corner), at(next)];
                part.density[axis] = part.density[axis].max(longest(unit, depth));
                // The device's y runs down as the card's does, clip space's up.
                let (own, across) = if axis == 0 {
                    (unit[0].x, unit[0].y)
                } else {
                    (-unit[0].y, unit[0].x)
                };
                part.upright &= across.abs() <= own * UPRIGHT_SLOPE;
            }
        }
        let extent = part.max - part.min;
        (part.density.is_finite() && extent.is_finite() && extent.min_element() > 0.0)
            .then_some(part)
    }

    /// The least part that holds both: what cards of one picture share.
    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
            density: self.density.max(other.density),
            upright: self.upright && other.upright,
        }
    }

    /// The texels that give each pixel of the part its own.
    fn texels(self) -> f64 {
        ((self.max - self.min) * self.density).element_product()
    }
}

/// The texels of a card its offscreen holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CardWindow {
    /// The whole card's texels at its density.
    card: DVec2,
    /// The window's first texel, counted from the card's top left.
    origin: DVec2,
    /// The window's size in texels, a whole number from 1 to the side's limit.
    size: DVec2,
    /// Whether the picture lies on the device's own grid: the card faces the
    /// view at the scene's own scale.
    flat: bool,
    /// Whether an axis has fewer texels than pixels, at a bound.
    pub(crate) clamped: bool,
}

impl CardWindow {
    /// The window over `shown` of a card of `size` logical units, no side past
    /// `max_side` texels.
    pub(crate) fn over(shown: ShownPart, size: DVec2, view: &CardView, max_side: f64) -> Self {
        let zoom = shown.density / view.scale;
        let same = (zoom - 1.0).abs().cmple(DVec2::splat(SAME_SCALE));
        let step = |zoom: f64, same: bool| {
            if same {
                view.scale
            } else {
                view.scale * ((zoom.log2() * STEPS_AN_OCTAVE).ceil() / STEPS_AN_OCTAVE).exp2()
            }
        };
        let wanted = DVec2::new(step(zoom.x, same.x), step(zoom.y, same.y));
        let extent = shown.max - shown.min;
        // Both axes together down to the texels allowed, from what is needed
        // and not from its step. An axis goes no lower than the scene's own
        // scale, and the other pays for what that leaves over.
        let allowed = TEXELS_A_PIXEL * view.px.element_product();
        let share = (allowed / shown.texels()).sqrt().min(2.0);
        let least = wanted.min(DVec2::splat(view.scale));
        let even = shown.density * share;
        let rest = allowed / (extent.element_product() * even.max(least));
        let shared = even.min(rest.yx()).min(wanted).max(least);
        let side = (DVec2::splat(max_side) / size)
            .max(DVec2::splat((max_side - EDGE_ROOM).max(1.0)) / extent)
            .min(DVec2::splat(MAX_CARD_TEXELS) / size);
        let density = shared.min(side);

        let card = (size * density).round().max(DVec2::ONE);
        // What the card really has once its edge lies on a texel.
        let real = card / size;
        let origin = ((shown.min * real - 1.0) / EDGE_STEP)
            .floor()
            .max(DVec2::ZERO)
            * EDGE_STEP;
        let end = (((shown.max * real + 1.0) / EDGE_STEP).ceil() * EDGE_STEP).min(card);
        // A part thinner than the texel its rounding left it has that texel.
        let origin = origin.min(card - 1.0);
        Self {
            card,
            origin,
            size: (end - origin).clamp(DVec2::ONE, DVec2::splat(max_side)),
            flat: shown.upright && same.all() && density == wanted,
            clamped: (density * (1.0 + SAME_SCALE)).cmplt(shown.density).any(),
        }
    }

    /// Whether one window over the union of `one` and `two`, parts of cards of
    /// `size`, serves both as well as a window each: at its density the union has
    /// no more texels than the two parts, no bound leaves it a density one of
    /// them has alone, and a card that rests on the device's grid still does.
    pub(crate) fn serves_both(
        one: ShownPart,
        two: ShownPart,
        size: DVec2,
        view: &CardView,
        max_side: f64,
    ) -> bool {
        let both = one.union(two);
        let [wide, one_alone, two_alone] = [both, one, two].map(|part| {
            let window = Self::over(part, size, view, max_side);
            let texels = ((part.max - part.min) * window.card / size).element_product();
            (window, texels)
        });
        let rests = one_alone.0.flat || two_alone.0.flat;
        wide.1 <= one_alone.1 + two_alone.1
            && wide
                .0
                .card
                .cmpge(one_alone.0.card.max(two_alone.0.card))
                .all()
            && (wide.0.flat || !rests)
    }

    /// The offscreen's size in texels.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "whole texel counts from 1 to the side's limit"
    )]
    pub(crate) fn texels(&self) -> (u32, u32) {
        (self.size.x as u32, self.size.y as u32)
    }

    /// From the card's logical units to the offscreen's texels.
    pub(crate) fn to_texels(self, size: DVec2) -> Matrix4 {
        let scale = self.card / size;
        Matrix4::translation(-self.origin.x, -self.origin.y, 0.0)
            * Matrix4::scaling(scale.x, scale.y, 1.0)
    }

    /// How the picture stands on the device's grid. A card that faces the view
    /// at the scene's scale draws as flat content does; under any other
    /// projection no texel is a pixel, and its glyphs are the distance fields
    /// ADR-0430 §1 gives a projection.
    pub(crate) fn motion(self) -> Motion {
        if self.flat {
            Motion::AtRest
        } else {
            Motion::Moving
        }
    }

    /// The scale, then the offset, that carry the card's `uv` to the window's.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ratios of texel counts up to 65 536"
    )]
    pub(crate) fn uv(self) -> [f32; 4] {
        let scale = self.card / self.size;
        let offset = -self.origin / self.size;
        [
            scale.x as f32,
            scale.y as f32,
            offset.x as f32,
            offset.y as f32,
        ]
    }
}

#[cfg(test)]
mod tests;
