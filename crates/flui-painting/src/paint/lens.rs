//! [`GlassLens`]: how a pane of glass bends what lies behind it (ADR-0576).

use std::f64::consts::FRAC_PI_4;

use flui_foundation::geometry::{Corners, Radius};

use super::{FilterLength, UnitAmount};

/// The curve the corners of a pane follow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CornerCurve {
    /// An arc of a circle, as of an `RRect`: a radius of half the height ends a pane in half circles.
    Circular,
    /// A superellipse of the fourth degree, as of an `RSuperellipse`: its bend grows from the side
    /// without a jump.
    #[default]
    Superellipse,
}

/// The light on the rim of a pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RimLight {
    angle: f64,
    strength: UnitAmount,
    width: FilterLength,
}

impl RimLight {
    /// A light from the upper left, as wide as a hairline.
    pub const DEFAULT: Self = Self {
        angle: -3.0 * FRAC_PI_4,
        strength: UnitAmount::new(0.55),
        width: FilterLength::new(1.5),
    };

    /// No light.
    pub const NONE: Self = Self {
        strength: UnitAmount::ZERO,
        ..Self::DEFAULT
    };

    /// Where the light comes from, in radians clockwise from the right of the screen. An angle that
    /// is no number is that of [`Self::DEFAULT`].
    #[must_use]
    pub const fn from_angle(mut self, angle: f64) -> Self {
        self.angle = if angle.is_finite() {
            angle
        } else {
            Self::DEFAULT.angle
        };
        self
    }

    /// How much of the light the rim that faces it returns.
    #[must_use]
    pub const fn strength(mut self, strength: UnitAmount) -> Self {
        self.strength = strength;
        self
    }

    /// How far from the edge the light reaches.
    #[must_use]
    pub const fn width(mut self, width: FilterLength) -> Self {
        self.width = width;
        self
    }

    /// The angle, strength and width.
    #[must_use]
    pub const fn parts(&self) -> (f64, UnitAmount, FilterLength) {
        (self.angle, self.strength, self.width)
    }
}

impl Default for RimLight {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The shape of a pane of glass and how its rim bends what lies behind it.
///
/// The pane is flat but for a bevel along its edge, round as a quarter of a circle. Behind the flat
/// part the backdrop stands where it is. Within the bevel a point shows what lies further inside, at
/// the edge itself [`depth`](Self::depth) further, so the rim squeezes the backdrop and turns it
/// over, as thick glass does. What is read never lies outside the pane's box on the screen.
///
/// ```
/// use flui_painting::paint::{FilterLength, GlassLens, UnitAmount};
///
/// let lens = GlassLens::new(24.0)
///     .depth(FilterLength::new(40.0))
///     .dispersion(UnitAmount::new(0.1));
/// assert_ne!(lens, GlassLens::new(24.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassLens {
    corners: Corners<Radius<f64>>,
    curve: CornerCurve,
    bevel: Option<FilterLength>,
    depth: Option<FilterLength>,
    dispersion: UnitAmount,
    light: RimLight,
}

impl GlassLens {
    /// A lens whose corners have one `radius`, as `BorderRadius::circular` takes it. A radius past
    /// half of a side is cut to it as the pane is drawn: an infinite one ends the pane in half
    /// circles, or their superellipses.
    #[must_use]
    pub fn new(radius: f64) -> Self {
        Self::with_corners(Corners::all(Radius::circular(radius)))
    }

    /// A lens with a radius for each corner, each cut to half of a side on its own. A radius that is
    /// negative or no number is none.
    #[must_use]
    pub const fn with_corners(corners: Corners<Radius<f64>>) -> Self {
        Self {
            corners: Corners {
                top_left: held(corners.top_left),
                top_right: held(corners.top_right),
                bottom_right: held(corners.bottom_right),
                bottom_left: held(corners.bottom_left),
            },
            curve: CornerCurve::Superellipse,
            bevel: None,
            depth: None,
            dispersion: UnitAmount::new(0.06),
            light: RimLight::DEFAULT,
        }
    }

    /// The curve of the corners.
    #[must_use]
    pub const fn curve(mut self, curve: CornerCurve) -> Self {
        self.curve = curve;
        self
    }

    /// How wide the bevel is: unless stated a fifth of the pane's shorter side, so that a line of text
    /// behind a low pane stays legible, and no more than 20. At most half of that side is drawn.
    #[must_use]
    pub const fn bevel(mut self, bevel: FilterLength) -> Self {
        self.bevel = Some(bevel);
        self
    }

    /// How much further inside the pane its very edge reads, 1.8 widths of the bevel unless stated. Zero bends nothing; it is
    /// held to what keeps the furthest colour within half of the pane's shorter side.
    #[must_use]
    pub const fn depth(mut self, depth: FilterLength) -> Self {
        self.depth = Some(depth);
        self
    }

    /// How much further blue is bent than green, and red less, as a part of the bend.
    #[must_use]
    pub const fn dispersion(mut self, dispersion: UnitAmount) -> Self {
        self.dispersion = dispersion;
        self
    }

    /// The light on the rim.
    #[must_use]
    pub const fn light(mut self, light: RimLight) -> Self {
        self.light = light;
        self
    }

    /// What the lens is made of, for the renderer.
    #[must_use]
    pub const fn parts(&self) -> LensParts {
        LensParts {
            corners: self.corners,
            curve: self.curve,
            bevel: self.bevel,
            depth: self.depth,
            dispersion: self.dispersion,
            light: self.light,
        }
    }
}

/// `radius` with both its lengths finite and none negative.
const fn held(radius: Radius<f64>) -> Radius<f64> {
    /// Longer than any side, and its square is finite.
    const LONGEST: f64 = 1e18;
    const fn length(length: f64) -> f64 {
        // `false` for a NaN.
        if length > 0.0 {
            length.min(LONGEST)
        } else {
            0.0
        }
    }
    Radius {
        x: length(radius.x),
        y: length(radius.y),
    }
}

/// The parts of a [`GlassLens`], named as its methods are.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
#[expect(missing_docs, reason = "each is the method of `GlassLens` of its name")]
pub struct LensParts {
    pub corners: Corners<Radius<f64>>,
    pub curve: CornerCurve,
    /// `None` where it follows the size of the pane ([`Self::rim_over`]).
    pub bevel: Option<FilterLength>,
    /// `None` where it follows the bevel ([`Self::rim_over`]).
    pub depth: Option<FilterLength>,
    pub dispersion: UnitAmount,
    pub light: RimLight,
}

impl LensParts {
    /// How wide the bevel is and how much further the edge reads on a pane whose shorter side is
    /// `side`, before either is held to the pane.
    #[must_use]
    pub fn rim_over(&self, side: f64) -> (f64, f64) {
        let bevel = (self.bevel).map_or_else(|| (0.2 * side.max(0.0)).min(20.0), FilterLength::get);
        let depth = self.depth.map_or(1.8 * bevel, FilterLength::get);
        (bevel, depth)
    }
}
