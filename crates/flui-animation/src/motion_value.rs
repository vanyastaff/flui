//! Conversion between UI values and fixed-width scalar components.
//!
//! [`MotionValue`] separates value representation from motion and ownership.
//! [`crate::AnimatedValue`] applies curves or springs to these components.

use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Offset, Rect, Size};
use flui_painting::Alignment;
use flui_painting::styling::{Color, PremultipliedOklab};

use crate::simulation::{SimulationError, SpeedLimit, Tolerance};

mod sealed {
    pub trait Vector {}
    impl<const N: usize> Vector for [f64; N] {}
}

/// The device pixels a length in logical pixels comes to rest within: half
/// of one, so the last frame of a spring changes at most the rounding of a
/// device pixel (ADR-0415 §2).
pub const REST_DEVICE_PIXELS: f64 = 0.5;

/// The distance a component of a value in its own units, a fraction, an
/// alignment or an Oklab channel, rests within (ADR-0415 §2).
const REST_UNITS: f64 = 0.001;

/// How close to its target a spring component must come to rest.
///
/// A [`MotionValue`] states one per component. A length resolves against the
/// device pixel ratio of the presentation the value moves on, at admission
/// and again when that ratio changes; any other component keeps its fixed
/// distance.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RestDistance {
    /// A length in logical pixels resting within this many device pixels of
    /// the target.
    DevicePixels(f64),
    /// A fixed distance in the component's own units (a fraction, an Oklab
    /// channel).
    Units(f64),
}

impl RestDistance {
    /// The tolerance this distance comes to at `ratio`, with a
    /// [`SpeedLimit::Derived`] speed.
    ///
    /// A `Units` distance must be finite and positive. A `DevicePixels`
    /// distance must also resolve to a finite, positive distance in logical
    /// pixels at [`DevicePixelRatio::MIN`] and at [`DevicePixelRatio::MAX`],
    /// so no later ratio resolves it to infinity or to zero.
    pub(crate) fn tolerance(self, ratio: DevicePixelRatio) -> Result<Tolerance, SimulationError> {
        match self {
            Self::Units(distance) => Tolerance::try_new(distance, SpeedLimit::Derived),
            Self::DevicePixels(device) => {
                Tolerance::try_new(device, SpeedLimit::Derived)?;
                if !DevicePixelRatio::MIN.to_logical(device).is_finite() {
                    return Err(SimulationError::Overflow);
                }
                Tolerance::try_new(
                    DevicePixelRatio::MAX.to_logical(device),
                    SpeedLimit::Derived,
                )?;
                Tolerance::try_new(ratio.to_logical(device), SpeedLimit::Derived)
            }
        }
    }
}

/// A fixed array of scalar components. Sealed so sample publication cannot
/// invoke a user-defined conversion while the controller commits its time.
pub trait AnimationVector:
    sealed::Vector + AsRef<[f64]> + AsMut<[f64]> + Copy + PartialEq + 'static
{
    /// The same fixed width holding one `E` per component (`[E; N]` for
    /// `[f64; N]`).
    type Each<E: Copy + 'static>: AsRef<[E]> + Copy;

    /// Number of scalar components, used to compose nested fixed-width values.
    const COMPONENTS: usize;

    /// The vector with every component zero.
    const ZERO: Self;
}

impl<const N: usize> AnimationVector for [f64; N] {
    type Each<E: Copy + 'static> = [E; N];

    const COMPONENTS: usize = N;

    const ZERO: Self = [0.0; N];
}

/// A value that can be decomposed into, and rebuilt from, a fixed-width vector
/// of scalar components, so each component can follow its own motion segment.
///
/// Implement it for a value whose components have independent motion, or derive
/// it for a nonempty struct whose fields implement this trait and `Lerp`.
/// Derived vectors concatenate fields in declaration order, including nested
/// structs; interpolation preserves each field's `Lerp` contract. Deriving
/// requires concrete component widths, since stable Rust cannot sum
/// generic-dependent widths in an array length. A derived field whose written
/// type is `f64` states its unit with `#[motion(length)]` or
/// `#[motion(fraction)]`.
/// Conversions run outside state borrows.
pub trait MotionValue: Clone {
    /// The scalar-component representation, e.g. `[f64; 4]` for a colour.
    /// `Copy` so it can be used as a scratch buffer; `AsRef`/`AsMut<[f64]>` so
    /// the motion core can iterate components generically.
    type Vector: AnimationVector;

    /// Decompose into scalar components.
    fn to_vector(&self) -> Self::Vector;

    /// Rebuild from scalar components.
    fn from_vector(v: Self::Vector) -> Self;

    /// How close to its target each component of a spring comes to rest, with
    /// the unit of each distance.
    ///
    /// A component that is a length in logical pixels states
    /// [`RestDistance::DevicePixels`]`(`[`REST_DEVICE_PIXELS`]`)`: it rests
    /// within half a device pixel of the presentation the value moves on, and
    /// a spring re-plans its rest when that presentation's ratio changes. Any
    /// other component states [`RestDistance::Units`] in its own units: a
    /// fraction, an alignment and a premultiplied Oklab channel use `0.001`.
    /// A derived value concatenates its fields' distances.
    ///
    /// Spring admission calls this once, outside state borrows, and refuses a
    /// `Units` distance that is not finite and positive, or a `DevicePixels`
    /// distance that is not finite and positive at the ratio of 1, overflows
    /// at [`DevicePixelRatio::MIN`] or resolves to zero at
    /// [`DevicePixelRatio::MAX`]. A sample or a ratio change calls no
    /// converter. Curve motion ignores rest distances. A custom converter
    /// chooses distances for its representation rather than transform a value
    /// through `to_vector` (a nonlinear conversion does not preserve errors).
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance>;
}
impl MotionValue for f64 {
    type Vector = [f64; 1];
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::Units(REST_UNITS)]
    }
    #[inline]
    fn to_vector(&self) -> Self::Vector {
        [*self]
    }
    #[inline]
    fn from_vector(v: Self::Vector) -> Self {
        v[0]
    }
}

impl MotionValue for Offset<f64> {
    type Vector = [f64; 2];
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::DevicePixels(REST_DEVICE_PIXELS); 2]
    }
    #[inline]
    fn to_vector(&self) -> Self::Vector {
        [self.dx, self.dy]
    }
    #[inline]
    fn from_vector(v: Self::Vector) -> Self {
        Offset::new(v[0], v[1])
    }
}

impl MotionValue for Size<f64> {
    type Vector = [f64; 2];
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::DevicePixels(REST_DEVICE_PIXELS); 2]
    }
    #[inline]
    fn to_vector(&self) -> Self::Vector {
        [self.width, self.height]
    }
    #[inline]
    fn from_vector(v: Self::Vector) -> Self {
        Size::new(v[0], v[1])
    }
}

/// Animates the four bounds in `[left, top, right, bottom]` order, matching
/// `Rect` interpolation. Inverted and degenerate rectangles remain unchanged
/// by conversion; consumers own any nonnegative-size requirement.
impl MotionValue for Rect<f64> {
    type Vector = [f64; 4];

    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::DevicePixels(REST_DEVICE_PIXELS); 4]
    }

    #[inline]
    fn to_vector(&self) -> Self::Vector {
        [self.min.x, self.min.y, self.max.x, self.max.y]
    }

    #[inline]
    fn from_vector([left, top, right, bottom]: Self::Vector) -> Self {
        Self::from_ltrb(left, top, right, bottom)
    }
}

impl MotionValue for EdgeInsets {
    type Vector = [f64; 4];
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::DevicePixels(REST_DEVICE_PIXELS); 4]
    }
    fn to_vector(&self) -> Self::Vector {
        [self.top, self.right, self.bottom, self.left]
    }
    fn from_vector([top, right, bottom, left]: Self::Vector) -> Self {
        Self::new(top, right, bottom, left)
    }
}

impl MotionValue for Alignment {
    type Vector = [f64; 2];
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::Units(REST_UNITS); 2]
    }
    fn to_vector(&self) -> Self::Vector {
        [self.x, self.y]
    }
    fn from_vector([x, y]: Self::Vector) -> Self {
        Self::new(x, y)
    }
}

/// Springs a colour in premultiplied Oklab (`L·α`, `a·α`, `b·α`, `α`), the space
/// `Tween<Color>` mixes in (ADR-0149): each component's spring carries its own
/// velocity, and a fade to transparent keeps the opaque end's hue.
impl MotionValue for Color {
    type Vector = [f64; 4];
    fn rest_distances() -> <Self::Vector as AnimationVector>::Each<RestDistance> {
        [RestDistance::Units(REST_UNITS); 4]
    }
    #[inline]
    fn to_vector(&self) -> Self::Vector {
        let p = self.to_premultiplied_oklab();
        [p.l, p.a, p.b, p.alpha].map(f64::from)
    }
    #[inline]
    fn from_vector(v: Self::Vector) -> Self {
        // f32 is the colour math's precision (ADR-0098 §2). A channel outside
        // sRGB keeps its extended value, as `Tween<Color>`'s does (ADR-0470 §1),
        // bounded where `Color` bounds it.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "spring components narrow to the f32 colour math"
        )]
        let [l, a, b, alpha] = v.map(|c| c as f32);
        Color::from_premultiplied_oklab(PremultipliedOklab { l, a, b, alpha })
    }
}
