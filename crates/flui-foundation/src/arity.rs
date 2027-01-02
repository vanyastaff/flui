//! Compile-time arity markers and bounded child indices for tree nodes.
//!
//! The arity system expresses a node's child-count constraint as a
//! zero-sized marker type. A render object names its marker in its type,
//! and the protocol code uses the marker to pick the child storage and
//! accessors it offers:
//!
//! ```ignore
//! use flui_foundation::{Exact, Fin, Leaf, Single, Variable};
//!
//! struct RenderText { /* ... */ }             // marker: Leaf
//! struct RenderPadding<C> { child: C }        // marker: Single
//! struct RenderSplitPane<A, B> { a: A, b: B } // marker: Exact<2>, indexed by Fin<2>
//! struct RenderFlex<C> { children: Vec<C> }   // marker: Variable
//! ```
//!
//! | Marker | Description | Use case |
//! |--------|-------------|----------|
//! | [`Leaf`] | 0 children | `RenderText`, `RenderColoredBox` |
//! | [`Optional`] | 0 or 1 child | `RenderSizedBox` |
//! | [`Single`] | exactly 1 child | `RenderPadding`, `RenderTransform` |
//! | [`Exact<N>`] | exactly N children | Fixed-slot layouts indexed by [`Fin<N>`] |
//! | [`AtLeast<N>`] | N or more children | Min-child layouts |
//! | [`Variable`] | any number | `RenderFlex`, `RenderStack` |
//! | [`Range<MIN, MAX>`] | bounded range (`MIN <= MAX`) | Constrained layouts |
//! | [`Never`] | uninhabited (`enum Never {}`) | Type-system bottom |
//!
//! [`Range`] is not in the crate prelude: a glob import would shadow
//! `std::ops::Range`.

use std::fmt::Debug;

// ============================================================================
// BOUNDED CHILD INDEX FIN<N>
// ============================================================================

/// A child index statically or dynamically proven to satisfy `index < N`.
///
/// Paired with [`Exact<N>`] on layout and paint contexts so fixed-arity render
/// objects address their children (`Fin::<2>::at::<0>()`, `Fin::<2>::at::<1>()`)
/// without magic out-of-range indices. `Fin<0>` has no valid value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fin<const N: usize>(usize);

impl<const N: usize> Fin<N> {
    /// Builds the child index `I` at compile time, failing to compile when `I >= N`.
    #[must_use]
    #[inline]
    #[track_caller]
    pub const fn at<const I: usize>() -> Self {
        assert!(
            I < N,
            "Fin::<N>::at::<I>() requires the child index I to be strictly below N"
        );
        Self(I)
    }

    /// Wraps `index` when `index < N`, or returns `None` past the arity bound.
    #[must_use]
    #[inline]
    pub const fn try_new(index: usize) -> Option<Self> {
        if index < N { Some(Self(index)) } else { None }
    }

    /// Returns the underlying index in `0..N`.
    #[must_use]
    #[inline]
    pub const fn get(self) -> usize {
        self.0
    }

    /// Iterates every valid child slot `0..N` in order.
    #[inline]
    pub fn all() -> impl DoubleEndedIterator<Item = Self> + ExactSizeIterator {
        (0..N).map(Self)
    }
}

// ============================================================================
// ARITY TRAITS
// ============================================================================

/// Compile-time marker trait for tree-node arity (child-count constraint).
///
/// Implemented by the canonical markers:
/// - [`Leaf`] (0 children)
/// - [`Optional`] (0 or 1 child)
/// - [`Exact<N>`] (exactly N children; `Single = Exact<1>`)
/// - [`AtLeast<N>`] (N or more children)
/// - [`Variable`] (any number)
/// - [`Range<MIN, MAX>`] (bounded range, `MIN <= MAX`)
/// - [`Never`] (uninhabited type-system bottom)
///
/// The trait is sealed: only the markers in this module implement it. It does
/// not require `Default` so that [`Never`] can be a genuinely uninhabited empty
/// `enum`; every inhabited marker implements `Default` on its own type.
/// Arity markers carry no thread bound: a marker names a child count decided on
/// the owner thread (ADR-0323 §4).
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an arity marker",
    label = "expected `Leaf`, `Optional`, `Variable`, `Exact<N>`, `AtLeast<N>`, `Range<MIN, MAX>`, or `Never`",
    note = "`Arity` is sealed: only the markers in `flui_foundation::arity` implement it, so a node's child count is checked at compile time rather than at layout"
)]
pub trait Arity: sealed::Sealed + Debug + Copy + 'static {
    /// Static description of this arity (e.g. `"Leaf"`, `"Exact<N>"`), for
    /// diagnostics.
    const DESCRIPTION: &'static str;

    /// Compile-time invariant for parameterized arities (`Exact<N>` requires
    /// `N >= 1`; `Range<MIN, MAX>` requires `MIN <= MAX`).
    const VALID: () = ();

    /// Check if a given child count is valid for this arity.
    ///
    /// `Leaf::validate_count(0) -> true`, `Leaf::validate_count(1) -> false`.
    /// `Single::validate_count(1) -> true`, etc.
    fn validate_count(count: usize) -> bool;
}

/// Marker trait for arities that can hold children (`Optional`, `Exact<N>`,
/// `AtLeast<N>`, `Variable`, `Range<MIN, MAX>`).
///
/// [`Leaf`] and [`Never`] do not implement this trait, so child layout and
/// placement methods on `LayoutContext` are rejected at compile time on leaf
/// render objects.
#[diagnostic::on_unimplemented(
    message = "`{Self}` admits no children",
    label = "a `Leaf` or `Never` render object has no children to lay out or position",
    note = "change `type Arity` to `Optional`, `Single`, `Exact<N>`, `AtLeast<N>`, `Range<MIN, MAX>`, or `Variable` if this render object hosts children"
)]
pub trait NonLeafArity: Arity {}

// ============================================================================
// SEALED TRAIT
// ============================================================================

mod sealed {
    use super::{AtLeast, Exact, Leaf, Never, Optional, Range, Variable};

    pub trait Sealed {}

    impl Sealed for Leaf {}
    impl Sealed for Optional {}
    impl<const N: usize> Sealed for Exact<N> {}
    impl<const N: usize> Sealed for AtLeast<N> {}
    impl Sealed for Variable {}
    impl<const MIN: usize, const MAX: usize> Sealed for Range<MIN, MAX> {}
    impl Sealed for Never {}
}

// ============================================================================
// LEAF (0 children)
// ============================================================================

/// Leaf arity: 0 children. For nodes that never have children
/// (e.g. `Text`, `Image`, `ColoredBox`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Leaf;

impl Arity for Leaf {
    const DESCRIPTION: &'static str = "Leaf";

    #[inline]
    fn validate_count(count: usize) -> bool {
        count == 0
    }
}

// ============================================================================
// OPTIONAL (0 or 1 child)
// ============================================================================

/// Optional arity: 0 or 1 child.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Optional;

impl Arity for Optional {
    const DESCRIPTION: &'static str = "Optional";

    #[inline]
    fn validate_count(count: usize) -> bool {
        count <= 1
    }
}

impl NonLeafArity for Optional {}

// ============================================================================
// EXACT<N> (exactly N children)
// ============================================================================

/// Exact arity: exactly `N` children at compile time (`N >= 1`; use [`Leaf`]
/// for 0 children).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exact<const N: usize>;

impl<const N: usize> Exact<N> {
    /// Constructs the arity marker after checking `N >= 1` at compile time.
    #[must_use]
    #[inline]
    #[track_caller]
    pub const fn new() -> Self {
        assert!(
            N >= 1,
            "Exact<N> requires N >= 1; use Leaf for a 0-child render object"
        );
        Self
    }
}

impl<const N: usize> Default for Exact<N> {
    #[inline]
    fn default() -> Self {
        const { <Self as Arity>::VALID };
        Self
    }
}

impl<const N: usize> Arity for Exact<N> {
    const DESCRIPTION: &'static str = "Exact<N>";
    const VALID: () = assert!(
        N >= 1,
        "Exact<N> requires N >= 1; use Leaf for a 0-child render object"
    );

    #[inline]
    fn validate_count(count: usize) -> bool {
        const { Self::VALID };
        count == N
    }
}

impl<const N: usize> NonLeafArity for Exact<N> {}

/// Single arity: exactly 1 child. Type alias for `Exact<1>` (most
/// common case: `Padding`, `Transform`, etc.).
pub type Single = Exact<1>;

// ============================================================================
// AT_LEAST<N> (N or more children)
// ============================================================================

/// `AtLeast` arity: N or more children at compile time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtLeast<const N: usize>;

impl<const N: usize> Arity for AtLeast<N> {
    const DESCRIPTION: &'static str = "AtLeast<N>";

    #[inline]
    fn validate_count(count: usize) -> bool {
        count >= N
    }
}

impl<const N: usize> NonLeafArity for AtLeast<N> {}

// ============================================================================
// VARIABLE (any number)
// ============================================================================

/// Variable arity: any number of children (Flex, Stack, Column).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Variable;

impl Arity for Variable {
    const DESCRIPTION: &'static str = "Variable";

    #[inline]
    fn validate_count(_count: usize) -> bool {
        true
    }
}

impl NonLeafArity for Variable {}

// ============================================================================
// RANGE<MIN, MAX> (bounded range)
// ============================================================================

/// Range arity: bounded range `[MIN, MAX]` checked at compile time (`MIN <= MAX`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range<const MIN: usize, const MAX: usize>;

impl<const MIN: usize, const MAX: usize> Default for Range<MIN, MAX> {
    #[inline]
    fn default() -> Self {
        const { <Self as Arity>::VALID };
        Self
    }
}

impl<const MIN: usize, const MAX: usize> Range<MIN, MAX> {
    /// Compile-time witness that the inclusive bound `[MIN, MAX]` is non-empty.
    pub const VALID_BOUNDS: () = assert!(MIN <= MAX, "Range<MIN, MAX> requires MIN <= MAX");

    /// Constructs the arity marker after checking `MIN <= MAX` at compile time.
    #[must_use]
    #[inline]
    #[track_caller]
    pub const fn new() -> Self {
        assert!(MIN <= MAX, "Range<MIN, MAX> requires MIN <= MAX");
        Self
    }
}

impl<const MIN: usize, const MAX: usize> Arity for Range<MIN, MAX> {
    const DESCRIPTION: &'static str = "Range<MIN, MAX>";
    const VALID: () = Self::VALID_BOUNDS;

    #[inline]
    fn validate_count(count: usize) -> bool {
        const { Self::VALID };
        count >= MIN && count <= MAX
    }
}

impl<const MIN: usize, const MAX: usize> NonLeafArity for Range<MIN, MAX> {}

// ============================================================================
// NEVER (uninhabited)
// ============================================================================

/// Never arity: uninhabited type-system bottom (`enum Never {}`).
///
/// No value of `Never` can ever be constructed, and `Never::validate_count`
/// rejects every child count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "Never is the uninhabited bottom arity, so an empty match over it must stay exhaustive"
)]
pub enum Never {}

impl Arity for Never {
    const DESCRIPTION: &'static str = "Never";

    #[inline]
    fn validate_count(_count: usize) -> bool {
        false
    }
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_validates_bounds() {
        assert!(!Range::<2, 5>::validate_count(1));
        assert!(Range::<2, 5>::validate_count(2));
        assert!(Range::<2, 5>::validate_count(5));
        assert!(!Range::<2, 5>::validate_count(6));
    }

    #[test]
    fn fin_constructs_valid_indices_and_refuses_out_of_bounds() {
        let zero = Fin::<3>::at::<0>();
        let two = Fin::<3>::at::<2>();
        assert_eq!(zero.get(), 0);
        assert_eq!(two.get(), 2);
        assert_eq!(Fin::<3>::try_new(1).map(Fin::get), Some(1));
        assert_eq!(Fin::<3>::try_new(3), None);
        assert_eq!(Fin::<0>::try_new(0), None);
        let all: Vec<usize> = Fin::<3>::all().map(Fin::get).collect();
        assert_eq!(all, vec![0, 1, 2]);
    }

    #[test]
    fn never_has_size_zero_and_admits_no_child_count() {
        assert_eq!(std::mem::size_of::<Never>(), 0);
        assert!(!Never::validate_count(0));
        assert!(!Never::validate_count(1));
    }
}
