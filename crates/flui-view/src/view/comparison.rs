//! What comparing an offered view with the one its element holds decided.

/// The answer of [`View::compare`](crate::View::compare): whether the offered view builds what
/// the held one built, or that nothing could tell.
///
/// [`Same`](Self::Same) skips the rebuild. [`Differs`](Self::Differs) and
/// [`Uncompared`](Self::Uncompared) take it; an uncompared rebuild is also counted in the build
/// report's [`builds_uncompared`](crate::FrameBuildReport::builds_uncompared), since it is the
/// one a comparison could have saved (ADR-0454).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ViewComparison {
    /// The two views build the same subtree: the element keeps its children.
    Same,
    /// The two views differ in something their build reads.
    Differs,
    /// Nothing decided: no field differs, and at least one could not be compared.
    Uncompared {
        /// The first field that could not be compared, by its name in the view's declaration
        /// (`"0"` for a tuple struct's first); `None` where the view states no comparison at
        /// all.
        field: Option<&'static str>,
    },
}

impl ViewComparison {
    /// [`Same`](Self::Same) when `equal`, else [`Differs`](Self::Differs): the answer of a
    /// view compared whole, as by its `PartialEq`.
    #[inline]
    #[must_use]
    pub const fn of_equal(equal: bool) -> Self {
        if equal { Self::Same } else { Self::Differs }
    }
}
