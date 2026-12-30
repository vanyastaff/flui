//! [`PointerGestures`]: the gestures of a pointer that not everyone can make, as a recognizer says it takes them and
//! an audit asks for another way to do the same (ADR-0596).
//!
//! It lives here because the two sides do not see each other: `flui-interaction` recognizes, and `flui-semantics`
//! knows what else an element offers.

use core::fmt;
use core::ops::{BitOr, BitOrAssign};

/// A set of gestures that ask more of a pointer than a press: a path, a second finger, a second press in time, a
/// long hold, another button or force.
///
/// A press that is let go is in no set: assistive technology and the keyboard make it as the element's action.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PointerGestures(u8);

impl PointerGestures {
    /// None of them.
    pub const NONE: Self = Self(0);
    /// A drag to the left or the right.
    pub const DRAG_X: Self = Self(1);
    /// A drag up or down.
    pub const DRAG_Y: Self = Self(1 << 1);
    /// A drag in any direction.
    pub const DRAG: Self = Self(Self::DRAG_X.0 | Self::DRAG_Y.0);
    /// A pinch, a rotation, or a tap of several fingers.
    pub const MULTIPOINT: Self = Self(1 << 2);
    /// A second tap soon after the first.
    pub const DOUBLE_TAP: Self = Self(1 << 3);
    /// A press held in place.
    pub const LONG_PRESS: Self = Self(1 << 4);
    /// A press of the secondary button.
    pub const SECONDARY_TAP: Self = Self(1 << 5);
    /// A press with force.
    pub const FORCE_PRESS: Self = Self(1 << 6);
    /// All of them.
    pub const ALL: Self = Self((1 << 7) - 1);

    /// Each of them by its name for people.
    const NAMES: [(Self, &'static str); 7] = [
        (Self::DRAG_X, "horizontal drag"),
        (Self::DRAG_Y, "vertical drag"),
        (Self::MULTIPOINT, "gesture of several fingers"),
        (Self::DOUBLE_TAP, "double tap"),
        (Self::LONG_PRESS, "long press"),
        (Self::SECONDARY_TAP, "secondary tap"),
        (Self::FORCE_PRESS, "force press"),
    ];

    /// Whether the set holds none.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every gesture of `other` is in this set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The gestures of this set that are in `other` too.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// The gestures of this set that are not in `other`.
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl BitOr for PointerGestures {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for PointerGestures {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// For people: `horizontal drag, long press`, or `none`.
impl fmt::Display for PointerGestures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("none");
        }
        let held = Self::NAMES.iter().filter(|(one, _)| self.contains(*one));
        for (at, (_, name)) in held.enumerate() {
            if at > 0 {
                f.write_str(", ")?;
            }
            f.write_str(name)?;
        }
        Ok(())
    }
}

impl fmt::Debug for PointerGestures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PointerGestures({self})")
    }
}
