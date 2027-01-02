//! Curve modifiers and erasure: `FlippedCurve`, `SharedCurve` and shared pointers.

use std::any::Any;
use std::fmt;
use std::rc::Rc;

use super::{Builtin, BuiltinCurve, Curve};
/// A curve that is the flipped version of another curve: the 180° rotation
/// `1.0 - curve.transform(1.0 - t)`, which turns an ease-in into an ease-out
/// while still mapping `0.0 → 0.0` and `1.0 → 1.0`.
///
/// It is the 180° rotation, not the vertical mirror `1.0 - curve.transform(t)`
/// — a mirror would invert every consumer expecting a rotation (a
/// `CurvedAnimation` reverse-curve default, most visibly).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FlippedCurve<C: Curve> {
    /// The curve to flip.
    pub curve: C,
}

impl<C: Curve> FlippedCurve<C> {
    /// Creates a new flipped curve.
    #[inline]
    #[must_use]
    pub const fn new(curve: C) -> Self {
        Self { curve }
    }
}

impl<C: Curve> Curve for FlippedCurve<C> {
    #[inline]
    fn transform(&self, t: f64) -> f64 {
        1.0 - self.curve.transform(1.0 - t)
    }

    fn slope(&self, t: f64) -> f64 {
        // d/dt [1 − c(1 − t)] = c'(1 − t); NaN and the outside-[0, 1] zero
        // carry through.
        self.curve.slope(1.0 - t)
    }

    fn transform_and_slope(&self, t: f64) -> (f64, f64) {
        let (v, s) = self.curve.transform_and_slope(1.0 - t);
        (1.0 - v, s)
    }

    fn is_builtin(&self) -> bool {
        self.curve.is_builtin()
    }

    fn builtin(&self) -> Option<BuiltinCurve> {
        Some(BuiltinCurve::new(Builtin::Flipped(self.curve.builtin()?)))
    }
}

/// A reference-counted, type-erased curve handle.
///
/// Wraps any `impl Curve + 'static` so that a single, stable
/// concrete type can be stored in widgets and animation controllers,
/// regardless of which specific curve is used.
///
/// `SharedCurve` implements `Curve + Clone + Debug`, with value
/// comparison for built-ins and identity comparison for custom curves.
///
/// # Equality
///
/// A curve this crate defines compares **by value**: two `SharedCurve`s wrapping
/// equal [`Cubic`](super::Cubic)s, [`ThreePointCubic`](super::ThreePointCubic)s, elastic, bounce or linear curves,
/// or an [`Interval`](super::Interval) or [`FlippedCurve`] of those, are equal however they
/// were built. A parent that rebuilds every frame with
/// `.curve(curves::EASE_IN_OUT)` therefore hands an implicit animation an
/// *unchanged* curve, and the animation keeps its run. Any other curve —
/// yours, a [`Split`](super::Split), or a combinator over one — compares by identity
/// (`Rc::ptr_eq`), because [`Curve`] has no equality of its own: reuse the
/// same handle (clone it) to keep it equal across rebuilds.
///
/// # Examples
///
/// ```
/// use flui_animation::{SharedCurve, Curve, curves, Elastic};
///
/// let curve = SharedCurve::new(Elastic::default());
/// assert_eq!(curve.transform(0.0), 0.0);
/// assert_eq!(curve.transform(1.0), 1.0);
///
/// // Built-in curves compare by value.
/// assert_eq!(SharedCurve::new(curves::EASE_IN), SharedCurve::new(curves::EASE_IN));
/// assert_ne!(SharedCurve::new(curves::EASE_IN), SharedCurve::new(curves::EASE_OUT));
/// ```
///
/// [`CurvedAnimation`]: crate::CurvedAnimation
#[derive(Clone)]
pub struct SharedCurve(CurveSource);

/// What an [`SharedCurve`] holds: a built-in curve's value, or an opaque curve.
#[derive(Clone)]
enum CurveSource {
    Builtin(BuiltinCurve),
    Custom(Rc<dyn Curve>),
}

impl PartialEq for SharedCurve {
    /// Value equality for built-in curves, identity otherwise — see the type
    /// doc.
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (CurveSource::Builtin(a), CurveSource::Builtin(b)) => a == b,
            (CurveSource::Custom(a), CurveSource::Custom(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

// Built-in curve parameters are validated finite, so value equality is
// reflexive.
impl Eq for SharedCurve {}

impl SharedCurve {
    /// Wrap `curve` in a reference-counted erased handle.
    ///
    /// A built-in curve is stored by value (and compares by value); any
    /// other curve is moved behind an `Rc`. Cloning is a reference-count
    /// bump either way. A handle handed back is itself, so it stays equal to
    /// the one it was cloned from:
    ///
    /// ```
    /// use flui_animation::{Curve, SharedCurve};
    ///
    /// struct Squared;
    /// impl Curve for Squared {
    ///     fn transform(&self, t: f64) -> f64 {
    ///         t * t
    ///     }
    /// }
    ///
    /// let curve = SharedCurve::new(Squared);
    /// assert_eq!(SharedCurve::new(curve.clone()), curve);
    /// ```
    pub fn new(curve: impl Curve + 'static) -> Self {
        if let Some(shared) = (&curve as &dyn Any).downcast_ref::<Self>() {
            return shared.clone();
        }
        Self(match curve.builtin() {
            Some(builtin) => CurveSource::Builtin(builtin),
            None => CurveSource::Custom(Rc::new(curve)),
        })
    }

    /// This curve as the one cubic Bézier it is: a [`Cubic`](super::Cubic) itself, and
    /// [`Linear`](super::Linear) as the straight one. `None` for any other curve.
    ///
    /// ```
    /// use flui_animation::{SharedCurve, curves};
    ///
    /// assert_eq!(SharedCurve::new(curves::EASE_IN).as_cubic(), Some(curves::EASE_IN));
    /// assert!(SharedCurve::new(curves::LINEAR).as_cubic().is_some());
    /// assert_eq!(SharedCurve::new(curves::ELASTIC_IN).as_cubic(), None);
    /// ```
    #[must_use]
    pub fn as_cubic(&self) -> Option<super::Cubic> {
        const STRAIGHT: super::Cubic = super::Cubic::new(0.0, 0.0, 1.0, 1.0);
        match &self.0 {
            CurveSource::Builtin(curve) => match curve.value() {
                Builtin::Linear => Some(STRAIGHT),
                Builtin::Cubic(cubic) => Some(*cubic),
                _ => None,
            },
            CurveSource::Custom(_) => None,
        }
    }
}

impl Curve for SharedCurve {
    fn transform(&self, t: f64) -> f64 {
        match &self.0 {
            CurveSource::Builtin(curve) => curve.transform(t),
            CurveSource::Custom(curve) => curve.transform(t),
        }
    }

    fn slope(&self, t: f64) -> f64 {
        match &self.0 {
            CurveSource::Builtin(curve) => curve.slope(t),
            CurveSource::Custom(curve) => curve.slope(t),
        }
    }

    fn transform_and_slope(&self, t: f64) -> (f64, f64) {
        match &self.0 {
            CurveSource::Builtin(curve) => curve.transform_and_slope(t),
            CurveSource::Custom(curve) => curve.transform_and_slope(t),
        }
    }

    fn is_builtin(&self) -> bool {
        matches!(self.0, CurveSource::Builtin(_))
    }

    fn builtin(&self) -> Option<BuiltinCurve> {
        match &self.0 {
            CurveSource::Builtin(curve) => Some(curve.clone()),
            CurveSource::Custom(_) => None,
        }
    }
}

impl fmt::Debug for SharedCurve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            CurveSource::Builtin(curve) => f.debug_tuple("SharedCurve").field(curve).finish(),
            // `Curve` does not require `Debug`.
            CurveSource::Custom(_) => f.debug_struct("SharedCurve").finish_non_exhaustive(),
        }
    }
}

/// Blanket impl so `Rc<dyn Curve>` can itself be used as a `Curve` where
/// object safety is all that matters. Use [`SharedCurve`] when a stable
/// concrete handle with configuration equality is needed.
impl<C: Curve + ?Sized> Curve for std::rc::Rc<C> {
    fn transform(&self, t: f64) -> f64 {
        (**self).transform(t)
    }

    fn slope(&self, t: f64) -> f64 {
        (**self).slope(t)
    }

    fn transform_and_slope(&self, t: f64) -> (f64, f64) {
        (**self).transform_and_slope(t)
    }

    fn is_builtin(&self) -> bool {
        (**self).is_builtin()
    }

    fn builtin(&self) -> Option<BuiltinCurve> {
        (**self).builtin()
    }
}
