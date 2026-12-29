//! `RenderFractionalTranslation`: one child, shown away from where it lies by a fraction of its
//! size, [`TranslationFraction`].

use flui_foundation::geometry::{Lerp, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{MotionTrack, TrackTime};
use flui_rendering::layout::{Hooks, Presented, Render, RenderConfig, Sampled, Through, Track};

use crate::shown::seen_elsewhere;

/// A 2D translation expressed as fractions of the translated subject's
/// own size.
///
/// `TranslationFraction { dx: -0.5, dy: 0.0 }` shifts the subject left
/// by half its own width; `{ dx: 1.0, dy: 0.0 }` shifts it right by
/// its full width (off-stage). The fractions are unit-less `f64`,
/// not pixels: an `Offset` carries logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TranslationFraction {
    /// Horizontal fraction (multiplied by `size.width` at use site).
    pub dx: f64,
    /// Vertical fraction (multiplied by `size.height` at use site).
    pub dy: f64,
}

impl TranslationFraction {
    /// The identity translation (zero on both axes).
    pub const ZERO: Self = Self { dx: 0.0, dy: 0.0 };

    /// Creates a new fractional offset.
    #[inline]
    #[must_use]
    pub const fn new(dx: f64, dy: f64) -> Self {
        Self { dx, dy }
    }

    /// Resolves this fraction against a concrete `size`, producing a
    /// logical-pixel [`Offset`] suitable for canvas math.
    #[inline]
    #[must_use]
    pub fn resolve(&self, size: Size) -> Offset {
        Offset::new(size.width * self.dx, size.height * self.dy)
    }
}

impl Sampled for TranslationFraction {
    fn is_usable(&self) -> bool {
        self.dx.is_finite() && self.dy.is_finite()
    }
}

/// Across and down.
impl Track<TranslationFraction> for (MotionTrack, MotionTrack) {
    fn has_settled_at(&self, value: &TranslationFraction, at: TrackTime) -> bool {
        self.0.has_settled_at(&value.dx, at) && self.1.has_settled_at(&value.dy, at)
    }
}

impl Lerp for TranslationFraction {
    /// Component-wise linear interpolation: the fraction itself is a plain
    /// unitless `f64` pair, so this is the same `a + (b - a) * t` every other
    /// `Lerp` scalar uses. Lets an `Animation<TranslationFraction>` (e.g.
    /// `flui-widgets`' `SlideTransition`) drive a `Tween<TranslationFraction>`
    /// directly instead of animating pixel-typed offsets and dividing back
    /// out by a size that may not be known yet.
    #[inline]
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        // Through `f64`'s overflow-aware interpolation: two finite fractions
        // on opposite sides of zero have a finite midpoint even where their
        // difference overflows.
        Self {
            dx: self.dx.lerp_to(&other.dx, t),
            dy: self.dy.lerp_to(&other.dy, t),
        }
    }
}

/// Normalized fractions rest within 0.001 of their target, like every other
/// normalized animated scalar.
impl flui_animation::MotionValue for TranslationFraction {
    type Vector = [f64; 2];
    fn rest_distances() -> [flui_animation::RestDistance; 2] {
        [flui_animation::RestDistance::Units(0.001); 2]
    }
    #[inline]
    fn to_vector(&self) -> Self::Vector {
        [self.dx, self.dy]
    }
    #[inline]
    fn from_vector(v: Self::Vector) -> Self {
        Self::new(v[0], v[1])
    }
}

/// A render object that shows its child moved by a [`TranslationFraction`] of the child's size.
///
/// The layout is the child's, and the box stays where it is. What is moved is the picture, what
/// assistive technology is told, and the hits, unless
/// [`transform_hit_tests`](Self::transform_hit_tests) is off: then the child is hit where it
/// lies.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderFractionalTranslation {
    #[affects(by = seen_elsewhere)]
    translation: TranslationFraction,
    #[affects(none)]
    transform_hit_tests: bool,
}

impl RenderFractionalTranslation {
    /// A box that moves its child by `translation`, and with `transform_hit_tests` its hits.
    #[must_use]
    pub const fn new(translation: TranslationFraction, transform_hit_tests: bool) -> Self {
        Self {
            translation,
            transform_hit_tests,
        }
    }

    /// A box whose child is hit where it is shown.
    #[must_use]
    pub const fn translated(translation: TranslationFraction) -> Self {
        Self::new(translation, true)
    }

    /// The move, in sizes of the child.
    #[must_use]
    pub const fn translation(&self) -> TranslationFraction {
        self.translation
    }

    /// Whether the child is hit where it is shown.
    #[must_use]
    pub const fn transform_hit_tests(&self) -> bool {
        self.transform_hit_tests
    }
}

impl Default for RenderFractionalTranslation {
    fn default() -> Self {
        Self::new(TranslationFraction::ZERO, true)
    }
}

impl Inspect for RenderFractionalTranslation {
    fn kind(&self) -> &'static str {
        "RenderFractionalTranslation"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("translation_dx", &self.translation.dx)
            .unit(Unit::Fraction);
        out.field("translation_dy", &self.translation.dy)
            .unit(Unit::Fraction);
        out.field("transform_hit_tests", &self.transform_hit_tests);
    }
}

impl Render for RenderFractionalTranslation {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .asks_child_outside_size()
        .present(|shown| {
            Some(
                Presented::moved_by(shown.node.translation.resolve(shown.size))
                    .hits_follow(shown.node.transform_hit_tests),
            )
        });
}
