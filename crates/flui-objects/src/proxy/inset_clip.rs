//! [`InsetClip`]: a shape cut out of a box, stated by its distance from the sides.

use flui_animation::{AnimationVector, MotionValue, REST_DEVICE_PIXELS, RestDistance};
use flui_foundation::geometry::{Corners, EdgeInsets};
use flui_layer::{ClipMotion, TrackTime};
use flui_rendering::layout::{Sampled, Track};

/// What a [`RenderAnimatedClip`](super::RenderAnimatedClip) leaves of its box: how far each side
/// stands inside it, and the radius of each corner.
///
/// An inset or a radius below zero is drawn as zero, and where two opposite sides meet nothing is
/// shown.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a box has four sides and four corners"
)]
pub struct InsetClip {
    /// How far each side stands inside the box.
    pub insets: EdgeInsets,
    /// The radius of each corner.
    pub radii: Corners,
}

impl InsetClip {
    /// The whole box, its corners square.
    pub const ZERO: Self = Self {
        insets: EdgeInsets::ZERO,
        radii: Corners::new(0.0, 0.0, 0.0, 0.0),
    };
}

/// The whole box.
impl Default for InsetClip {
    fn default() -> Self {
        Self::ZERO
    }
}

impl Sampled for InsetClip {
    fn is_usable(&self) -> bool {
        self.to_vector().iter().all(|value| value.is_finite())
    }
}

impl Track<InsetClip> for ClipMotion {
    fn settled(&self, at: TrackTime) -> Option<InsetClip> {
        (self.settles_at() <= at).then(|| {
            let (insets, radii) = self.at(TrackTime::REST);
            InsetClip { insets, radii }
        })
    }
}

/// The insets from the top clockwise, then the radii from the top left clockwise.
impl MotionValue for InsetClip {
    type Vector = [f64; 8];

    fn to_vector(&self) -> Self::Vector {
        let Self { insets, radii } = self;
        [
            insets.top,
            insets.right,
            insets.bottom,
            insets.left,
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]
    }

    fn from_vector([top, right, bottom, left, tl, tr, br, bl]: Self::Vector) -> Self {
        Self {
            insets: EdgeInsets::new(top, right, bottom, left),
            radii: Corners::new(tl, tr, br, bl),
        }
    }

    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::DevicePixels(REST_DEVICE_PIXELS); 8]
    }
}
