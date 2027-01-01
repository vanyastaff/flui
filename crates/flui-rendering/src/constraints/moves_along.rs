//! How far a sliver is shown right by a move of the content alone (ADR-0639 §3).

use std::hash::{Hash, Hasher};

/// How far the content may scroll from where it is laid out, back and on in the direction the sliver
/// grows, while a move of the picture shows the sliver as a layout there would. Past that only a
/// frame knows the picture, so a viewport whose frame is late stops its content there.
///
/// Most slivers move along [freely](Self::FREELY). The items of a wheel, which are bent by where they
/// stand, do [not](Self::NOT) at all. A header that shrinks under the edge does outside the stretch
/// in which it shrinks:
///
/// ```
/// # use flui_rendering::constraints::MovesAlong;
/// // It comes to the edge 300 px from here and has shrunk by 120 px after that.
/// let moves = MovesAlong::outside(300.0, 420.0);
/// assert_eq!((moves.back(), moves.on()), (f64::INFINITY, 300.0));
/// assert_eq!(MovesAlong::outside(-50.0, 70.0), MovesAlong::NOT);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovesAlong {
    back: f64,
    on: f64,
}

impl MovesAlong {
    /// However far the content scrolls.
    pub const FREELY: Self = Self {
        back: f64::INFINITY,
        on: f64::INFINITY,
    };

    /// Each offset shows another picture.
    pub const NOT: Self = Self { back: 0.0, on: 0.0 };

    /// As far as the stretch of the scroll from `from` to `to`, both told from here, in which the
    /// picture changes. An empty stretch, or one with an end that is not a number, changes nothing.
    #[must_use]
    pub const fn outside(from: f64, to: f64) -> Self {
        if from.is_nan() || to.is_nan() || from >= to {
            Self::FREELY
        } else if from >= 0.0 {
            Self {
                // No negative zero, which would be another value to a hash.
                on: from + 0.0,
                ..Self::FREELY
            }
        } else if to <= 0.0 {
            Self {
                back: 0.0 - to,
                ..Self::FREELY
            }
        } else {
            Self::NOT
        }
    }

    /// As far as both do.
    #[must_use]
    pub const fn and(self, other: Self) -> Self {
        Self {
            back: self.back.min(other.back),
            on: self.on.min(other.on),
        }
    }

    /// The same for content that grows the other way.
    #[must_use]
    pub const fn mirrored(self) -> Self {
        Self {
            back: self.on,
            on: self.back,
        }
    }

    /// How far the content may scroll back.
    #[must_use]
    pub const fn back(self) -> f64 {
        self.back
    }

    /// How far the content may scroll on.
    #[must_use]
    pub const fn on(self) -> f64 {
        self.on
    }
}

// No field is ever not a number.
impl Eq for MovesAlong {}

impl Hash for MovesAlong {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.back.to_bits(), self.on.to_bits()).hash(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_as_far_as_the_nearest_stretch_on_each_side() {
        let moves = MovesAlong::outside(30.0, 40.0)
            .and(MovesAlong::outside(-90.0, -20.0))
            .and(MovesAlong::outside(50.0, 60.0));
        assert_eq!((moves.back(), moves.on()), (20.0, 30.0));
        assert_eq!(
            (moves.mirrored().back(), moves.mirrored().on()),
            (30.0, 20.0)
        );
    }

    #[test]
    fn stands_at_the_edge_of_a_stretch_and_not_in_an_empty_one() {
        assert_eq!(MovesAlong::outside(-0.0, 10.0).on(), 0.0);
        assert_eq!(MovesAlong::outside(-10.0, 0.0).back(), 0.0);
        assert_eq!(MovesAlong::outside(5.0, 5.0), MovesAlong::FREELY);
        assert_eq!(MovesAlong::outside(f64::NAN, 5.0), MovesAlong::FREELY);
    }
}
