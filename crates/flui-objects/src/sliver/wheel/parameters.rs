//! What a wheel is configured with. Each parameter is a type whose values keep every pose of
//! [`WheelGeometry`](super::WheelGeometry) finite, so the geometry has no refusal of its own for them.

use crate::sliver::MAX_ITEM_EXTENT;

/// A wheel's parameter outside the values it takes, NaN included.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("a wheel's {parameter} is {value}, outside {least}..={greatest}")]
#[non_exhaustive]
pub struct WheelParameterError {
    /// The parameter, as a phrase.
    pub parameter: &'static str,
    /// The value refused.
    pub value: f64,
    /// The least value it takes.
    pub least: f64,
    /// The greatest value it takes.
    pub greatest: f64,
}

macro_rules! wheel_parameters {
    ($(
        $(#[$doc:meta])*
        $name:ident, $parameter:literal, $least:expr, $greatest:expr;
    )+) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
        pub struct $name(f64);

        impl $name {
            /// `value`, or the error that names the values it takes.
            pub fn try_new(value: f64) -> Result<Self, WheelParameterError> {
                let (least, greatest) = ($least, $greatest);
                if (least..=greatest).contains(&value) {
                    Ok(Self(value))
                } else {
                    Err(WheelParameterError {
                        parameter: $parameter,
                        value,
                        least,
                        greatest,
                    })
                }
            }

            /// The value.
            #[must_use]
            pub const fn get(self) -> f64 {
                self.0
            }
        }
    )+};
}

wheel_parameters! {
    /// The extent of every item along the scroll axis, in logical pixels: from 1 to
    /// [`MAX_ITEM_EXTENT`].
    WheelItemExtent, "item extent", 1.0, MAX_ITEM_EXTENT;

    /// The cylinder's diameter over the viewport's extent, from 0.01 to 100. Below 1 the items
    /// bend out of sight inside the viewport.
    WheelDiameterRatio, "diameter ratio", 0.01, 100.0;

    /// How strongly distance shrinks an item, from 0 (not at all) to 0.01.
    WheelPerspective, "perspective", 0.0, 0.01;

    /// How much closer than on a flat list the items stand along the cylinder, from 0.01 to 100.
    /// At 1.45 a wheel holds 1.45 times the items.
    WheelSqueeze, "squeeze", 0.01, 100.0;

    /// How far the cylinder's middle stands from the viewport's across the scroll axis, in
    /// extents of the viewport, from -100 to 100. The items lean towards it.
    WheelOffAxisFraction, "off-axis fraction", -100.0, 100.0;

    /// The scale of the item at the centre, from 0.01 to 100. It falls to 1 over one item.
    WheelMagnification, "magnification", 0.01, 100.0;

    /// How opaque an item one place or more from the centre is, from 0 to 1. Nearer ones are
    /// on their way from it to 1.
    WheelOpacity, "off-centre opacity", 0.0, 1.0;
}

/// The cylinder a wheel's items lie on and the magnifier over its centre.
///
/// The default is a cylinder of twice the viewport's extent under a perspective of 0.003, without
/// a magnifier.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct WheelShape {
    /// The cylinder's diameter over the viewport's extent.
    pub diameter_ratio: WheelDiameterRatio,
    /// How strongly distance shrinks an item.
    pub perspective: WheelPerspective,
    /// How much closer the items stand than on a flat list.
    pub squeeze: WheelSqueeze,
    /// How far the cylinder's middle stands from the viewport's.
    pub off_axis_fraction: WheelOffAxisFraction,
    /// The scale of the item at the centre.
    pub magnification: WheelMagnification,
}

impl Default for WheelShape {
    fn default() -> Self {
        Self {
            diameter_ratio: WheelDiameterRatio(2.0),
            perspective: WheelPerspective(0.003),
            squeeze: WheelSqueeze(1.0),
            off_axis_fraction: WheelOffAxisFraction(0.0),
            magnification: WheelMagnification(1.0),
        }
    }
}

impl WheelOpacity {
    /// Every item is as opaque as the one at the centre.
    pub const OPAQUE: Self = Self(1.0);
}
