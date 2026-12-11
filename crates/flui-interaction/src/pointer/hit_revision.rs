//! [`HitRevision`]: a name for one state of what a hit test reads.

/// A name for one state of everything a hit test at a fixed position reads: two hit tests at
/// the same position, for the same kind of pointer, asked under equal revisions answer the
/// same.
///
/// A revision is built from counts that only grow, each counting the changes of one part of
/// that state ([`Self::new`]); [`Self::join`] names a state made of several parts. A count may
/// grow without its part changing in a way a hit test sees, which costs a hit test that was not
/// needed and nothing else; a part that changes without its count growing breaks the promise.
///
/// The hover refresh after a frame ([`MouseTracker::refresh_devices`](super::MouseTracker::refresh_devices))
/// keeps the hover of a pointer that has not moved while the revision it last hit-tested under
/// still holds.
///
/// ```rust
/// use flui_interaction::pointer::HitRevision;
///
/// let tree = HitRevision::new(7);
/// let surfaces = HitRevision::new(2);
/// let before = tree.join(surfaces);
/// assert_eq!(before, HitRevision::new(7).join(HitRevision::new(2)));
/// // Either part growing names another state.
/// assert_ne!(before, HitRevision::new(8).join(surfaces));
/// assert_ne!(before, tree.join(HitRevision::new(3)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HitRevision(u64);

impl HitRevision {
    /// The revision named by `count`, a count of changes that only grows.
    #[must_use]
    pub const fn new(count: u64) -> Self {
        Self(count)
    }

    /// The revision of a state made of this part and `other`.
    ///
    /// Each part is a count that only grows, so their sum grows whenever either part does and
    /// holds only while both do: an equal join means neither part changed. The sum wraps
    /// rather than overflows, which no count of changes reaches.
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        Self(self.0.wrapping_add(other.0))
    }
}
