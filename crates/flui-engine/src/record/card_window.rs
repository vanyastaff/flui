//! What of a 3D card's picture its offscreen holds, and how densely
//! (ADR-0543): the part of the card the camera shows, with at least a texel
//! for each device pixel it is shown at.

use flui_foundation::geometry::Matrix4;
use flui_layer::Motion;
use flui_painting::scene3d::CardScene3d;
use glam::{DVec2, DVec3};

use super::homography::{Polygon, clip};

/// The steps a density takes between a scale and its double: the least of them
/// that is enough fills under 1.19 times the texels a side needs.
const STEPS_AN_OCTAVE: f64 = 4.0;

/// How far from the scene's own scale an axis may be shown and still have it.
const SAME_SCALE: f64 = 0.01;

/// The texels a window's edges lie on multiples of, or at the card's own edge.
const EDGE_STEP: f64 = 64.0;

/// The room on a side for the whole card's rounding, for a texel of filtering past each edge and for the
/// rounding of both to [`EDGE_STEP`].
const EDGE_ROOM: f64 = 2.0 * (EDGE_STEP + 1.0) + 1.0;

/// The most texels the shown part has for one device pixel of the scene's box.
const TEXELS_A_PIXEL: f64 = 4.0;

/// The most texels a whole card has on a side at its density: up to here the
/// quad's `f32` coordinates tell a hundredth of a texel.
const MAX_CARD_TEXELS: f64 = 65_536.0;

/// The points between two corners an edge's density is read at. Between two of
/// them it changes too little to matter: only a card turned about two axes
/// peaks off a corner at all.
const EDGE_READS: u32 = 8;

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
        let px = DVec2::new(f64::from(px.0), f64::from(px.1));
        let aspect = if height > 1e-4 {
            width / height
        } else {
            px.x / px.y
        };
        Self {
            clip_from_world: group
                .effective_camera(height.max(1.0))
                .view_projection_matrix(aspect),
            px,
            scale: (px.element_product() / (width * height)).sqrt(),
        }
    }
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
        };
        for (index, &corner) in shown.iter().enumerate() {
            part.min = part.min.min(corner.truncate());
            part.max = part.max.max(corner.truncate());
            let next = shown[(index + 1) % shown.len()];
            for read in 0..EDGE_READS {
                let point = corner.lerp(next, f64::from(read) / f64::from(EDGE_READS));
                let depth = w.dot(point);
                let column = |axis: fn(DVec3) -> f64| {
                    let along =
                        |clip: DVec3| (axis(clip) - clip.dot(point) / depth * axis(w)) / depth;
                    (DVec2::new(along(x), along(y)) * view.px / 2.0).length()
                };
                part.density = part
                    .density
                    .max(DVec2::new(column(|a| a.x), column(|a| a.y)));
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
        }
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
        let step = |density: f64| {
            let zoom = density / view.scale;
            if (zoom - 1.0).abs() <= SAME_SCALE {
                view.scale
            } else {
                view.scale * ((zoom.log2() * STEPS_AN_OCTAVE).ceil() / STEPS_AN_OCTAVE).exp2()
            }
        };
        let wanted = DVec2::new(step(shown.density.x), step(shown.density.y));
        let extent = shown.max - shown.min;
        // Both axes together down to the pixels' share, and neither past the
        // scene's own scale on the way.
        let texels = (wanted * extent).element_product();
        let share = (TEXELS_A_PIXEL * view.px.element_product() / texels)
            .sqrt()
            .min(1.0);
        let shared = (wanted * share).max(wanted.min(DVec2::splat(view.scale)));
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
            flat: wanted == DVec2::splat(view.scale) && density == wanted,
            clamped: (density * (1.0 + SAME_SCALE)).cmplt(shown.density).any(),
        }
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
