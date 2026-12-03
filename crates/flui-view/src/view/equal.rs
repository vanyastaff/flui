//! Whether a derived view equals the one its element holds, decided by the view's
//! `PartialEq` when it has one.
//!
//! `#[derive(StatelessView)]` and `#[derive(StatefulView)]` write
//! [`View::should_skip_rebuild`](crate::View::should_skip_rebuild) as
//! `(&Pair(self, prev)).equal()` with both traits below in scope. Method lookup tries
//! [`ByPartialEq`] first, which takes the pair by reference, and reaches [`Uncompared`], which
//! takes a reference to that reference, only for a type without `PartialEq`. So `View` carries
//! no `PartialEq` bound, and a view type states the comparison by deriving the trait
//! (ADR-0412).

/// The offered view and the held one.
#[derive(Debug)]
pub struct Pair<'a, V>(pub &'a V, pub &'a V);

/// A view type with `PartialEq`: the rebuild is skipped when the views compare equal.
pub trait ByPartialEq {
    /// Whether the two views are equal.
    fn equal(&self) -> bool;
}

impl<V: PartialEq> ByPartialEq for Pair<'_, V> {
    #[inline]
    fn equal(&self) -> bool {
        self.0 == self.1
    }
}

/// A view type without `PartialEq`: an offered view is always taken.
pub trait Uncompared {
    /// `false`: nothing says the two views are equal.
    fn equal(&self) -> bool;
}

impl<V> Uncompared for &Pair<'_, V> {
    #[inline]
    fn equal(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{ByPartialEq as _, Pair, Uncompared as _};

    #[derive(PartialEq)]
    struct Compared(u8);
    struct Opaque;

    #[test]
    #[expect(
        clippy::needless_borrow,
        reason = "the borrow is the lookup the derives write"
    )]
    fn a_pair_compares_by_partial_eq_only_where_the_type_has_it() {
        assert!((&Pair(&Compared(1), &Compared(1))).equal());
        assert!(!(&Pair(&Compared(1), &Compared(2))).equal());
        assert!(!(&Pair(&Opaque, &Opaque)).equal());
    }
}
