//! Float equality that agrees with the canonical bits the layout types hash.
//!
//! The constraint, geometry and parent-data types implement `Eq` and hash their floats with
//! [`canonical_bits_f64`](flui_foundation::geometry::canonical_bits_f64), which folds `-0.0`
//! into `+0.0` and every NaN into one value. Their `PartialEq` compares with [`same`], which
//! makes the same two values equal: a value holding NaN is equal to itself, as `Eq` promises,
//! and is found again as a map key.

use flui_foundation::geometry::Offset;

/// Whether `a` and `b` are the same layout value: equal as floats, or both NaN.
#[inline]
pub(crate) fn same(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

/// [`same`] for an optional value: both absent, or both present and the same.
#[inline]
pub(crate) fn same_opt(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// [`same`] for both axes of an offset.
#[inline]
pub(crate) fn same_offset(a: Offset, b: Offset) -> bool {
    same(a.dx, b.dx) && same(a.dy, b.dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nan_is_the_same_as_nan_and_zero_as_negative_zero() {
        assert!(same(f64::NAN, f64::NAN));
        assert!(same(0.0, -0.0));
        assert!(same(f64::INFINITY, f64::INFINITY));
        assert!(!same(f64::NAN, 0.0));
        assert!(!same(0.0, f64::NAN));
        assert!(!same(1.0, 2.0));
    }

    #[test]
    fn an_absent_value_is_only_the_same_as_an_absent_one() {
        assert!(same_opt(None, None));
        assert!(same_opt(Some(f64::NAN), Some(f64::NAN)));
        assert!(same_opt(Some(1.0), Some(1.0)));
        assert!(!same_opt(Some(1.0), None));
        assert!(!same_opt(None, Some(1.0)));
        assert!(!same_opt(Some(1.0), Some(2.0)));
    }

    #[test]
    fn an_offset_is_the_same_on_both_axes() {
        assert!(same_offset(
            Offset::new(f64::NAN, 1.0),
            Offset::new(f64::NAN, 1.0)
        ));
        assert!(!same_offset(Offset::new(1.0, 1.0), Offset::new(1.0, 2.0)));
        assert!(!same_offset(Offset::new(1.0, 1.0), Offset::new(2.0, 1.0)));
    }
}
