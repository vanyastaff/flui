//! The frame the sides of a decoration are in, and the parts that name a side (ADR-0579 §1).

use std::fmt::Debug;

use flui_foundation::TextDirection;
use flui_foundation::geometry::CoordinateSpace;

use super::{Border, BorderDirectional, BorderRadius, BorderRadiusDirectional};
use crate::{Alignment, AlignmentGeometry};

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Physical {}
    impl Sealed for super::Logical {}
}

/// The frame the sides of a [`BoxDecoration`](super::BoxDecoration) are in: [`Physical`] or
/// [`Logical`]. It names the type of each part that has a side.
pub trait Sides: sealed::Sealed + Clone + Debug + PartialEq + 'static {
    /// A border of the four sides.
    type Border<T: CoordinateSpace>: Copy + Debug + PartialEq;
    /// The radii of the four corners.
    type BorderRadius: Copy + Debug + PartialEq;
    /// Where in the box a gradient or an image is held.
    type Anchor: Copy + Debug + PartialEq;
}

/// Left and right: the frame a painter draws in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a type with no values names a frame"
)]
pub enum Physical {}

/// Start and end, which follow the text direction. A part in this frame may still name the left
/// and the right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a type with no values names a frame"
)]
pub enum Logical {}

impl Sides for Physical {
    type Border<T: CoordinateSpace> = Border<T>;
    type BorderRadius = BorderRadius;
    type Anchor = Alignment;
}

impl Sides for Logical {
    type Border<T: CoordinateSpace> = BorderGeometry<T>;
    type BorderRadius = BorderRadiusGeometry;
    type Anchor = AlignmentGeometry;
}

/// A border of physical sides, or of sides that follow the text direction.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a border is absolute or follows the text direction"
)]
pub enum BorderGeometry<T: CoordinateSpace = f64> {
    /// A border whose left and right stay.
    Absolute(Border<T>),
    /// A border whose start and end follow the text direction.
    Directional(BorderDirectional<T>),
}

impl<T: CoordinateSpace> BorderGeometry<T> {
    /// The border in text that runs in `direction`.
    #[inline]
    #[must_use]
    pub const fn resolve(self, direction: TextDirection) -> Border<T> {
        match self {
            Self::Absolute(border) => border,
            Self::Directional(border) => border.resolve(direction),
        }
    }
}

impl<T: CoordinateSpace> From<Border<T>> for BorderGeometry<T> {
    #[inline]
    fn from(border: Border<T>) -> Self {
        Self::Absolute(border)
    }
}

impl<T: CoordinateSpace> From<BorderDirectional<T>> for BorderGeometry<T> {
    #[inline]
    fn from(border: BorderDirectional<T>) -> Self {
        Self::Directional(border)
    }
}

/// The radii of physical corners, or of corners that follow the text direction.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a radius is absolute or follows the text direction"
)]
pub enum BorderRadiusGeometry {
    /// Radii whose left and right stay.
    Absolute(BorderRadius),
    /// Radii whose start and end follow the text direction.
    Directional(BorderRadiusDirectional),
}

impl BorderRadiusGeometry {
    /// The radii in text that runs in `direction`.
    #[inline]
    #[must_use]
    pub const fn resolve(self, direction: TextDirection) -> BorderRadius {
        match self {
            Self::Absolute(radius) => radius,
            Self::Directional(radius) => radius.resolve(direction),
        }
    }
}

impl From<BorderRadius> for BorderRadiusGeometry {
    #[inline]
    fn from(radius: BorderRadius) -> Self {
        Self::Absolute(radius)
    }
}

impl From<BorderRadiusDirectional> for BorderRadiusGeometry {
    #[inline]
    fn from(radius: BorderRadiusDirectional) -> Self {
        Self::Directional(radius)
    }
}
