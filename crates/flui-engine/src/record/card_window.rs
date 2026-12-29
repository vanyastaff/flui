//! What of a 3D card's picture its offscreen holds, and how densely
//! (ADR-0543): the part of the card the camera shows, with at least a texel
//! for each device pixel it is shown at.

use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_layer::Motion;
use flui_painting::scene3d::{self, CardScene3d};
use glam::{DVec2, Vec2Swizzles as _};

use super::spatial::camera_aspect;

/// The texels a window's edges lie on multiples of, or at the card's own edge.
const EDGE_STEP: f64 = 64.0;

/// The room on a side for the whole card's rounding, for a texel of filtering
/// past each edge and for the rounding of both to [`EDGE_STEP`].
const EDGE_ROOM: f64 = 2.0 * (EDGE_STEP + 1.0) + 1.0;

/// The most texels a whole card has on a side at its density: up to here the
/// quad's `f32` coordinates tell a hundredth of a texel.
const MAX_CARD_TEXELS: f64 = 65_536.0;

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
        // The card counts from its top left with y down, its transform from its centre with y up.
        let from_corner = Matrix4::translation(-size.x / 2.0, size.y / 2.0, 0.0)
            * Matrix4::scaling(1.0, -1.0, 1.0);
        let shown = scene3d::ShownPart::of(
            Rect::from_ltrb(0.0, 0.0, size.x, size.y),
            &(view.clip_from_world * *transform * from_corner),
            Size::new(view.px.x, view.px.y),
        )?;
        Some(Self {
            min: DVec2::new(shown.part.left(), shown.part.top()),
            max: DVec2::new(shown.part.right(), shown.part.bottom()),
            density: DVec2::from_array(shown.density),
            upright: shown.is_upright,
        })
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
        let same = (zoom - 1.0)
            .abs()
            .cmple(DVec2::splat(scene3d::ShownPart::SAME_SCALE));
        let wanted = zoom.map(scene3d::ShownPart::step) * view.scale;
        let extent = shown.max - shown.min;
        // Both axes together down to the texels allowed, from what is needed
        // and not from its step. An axis goes no lower than the scene's own
        // scale, and the other pays for what that leaves over.
        let allowed = scene3d::ShownPart::TEXELS_A_PIXEL * view.px.element_product();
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
        Self {
            card,
            origin,
            size: (end - origin).clamp(DVec2::ONE, DVec2::splat(max_side)),
            flat: shown.upright && same.all() && density == wanted,
            clamped: (density * (1.0 + scene3d::ShownPart::SAME_SCALE))
                .cmplt(shown.density)
                .any(),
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
