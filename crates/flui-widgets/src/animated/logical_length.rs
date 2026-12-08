//! A length in logical pixels as an animated property.

use flui_animation::{AnimationVector, MotionValue, REST_DEVICE_PIXELS, RestDistance};

/// A width, height or edge offset in logical pixels. A bare `f64` motion
/// value is a fraction resting within `0.001`; a length rests within half a
/// device pixel of the presentation it moves on (ADR-0415 §2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LogicalLength(pub(super) f64);

impl MotionValue for LogicalLength {
    type Vector = [f64; 1];

    #[inline]
    fn to_vector(&self) -> Self::Vector {
        [self.0]
    }

    #[inline]
    fn from_vector([length]: Self::Vector) -> Self {
        Self(length)
    }

    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::DevicePixels(REST_DEVICE_PIXELS)]
    }
}
