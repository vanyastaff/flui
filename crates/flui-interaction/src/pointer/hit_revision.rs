//! [`HitRevision`]: a name for one state of what a hit test reads.

/// A name for one state of everything a hit test at a fixed position reads: two hit tests at
/// the same position, for the same kind of pointer, asked of the same source under equal
/// revisions answer the same.
///
/// A source names its states by a count of their changes that only grows ([`Self::new`]), so
/// two revisions compare only when the same source issued them: a pipeline owner's revision
/// says nothing of another owner's tree. A count may grow without a change a hit test sees,
/// which costs a hit test that was not needed and nothing else; a change that leaves the count
/// where it was breaks the promise.
///
/// The hover refresh after a frame ([`MouseTracker::refresh_devices`](super::MouseTracker::refresh_devices))
/// keeps the hover of a pointer that has not moved while the revision it last hit-tested under
/// still holds.
///
/// ```rust
/// use flui_interaction::pointer::HitRevision;
///
/// let before = HitRevision::new(7);
/// assert_eq!(before, HitRevision::new(7), "no change since");
/// assert_ne!(before, HitRevision::new(8), "a change since");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HitRevision(u64);

impl HitRevision {
    /// The revision named by `count`, its source's count of changes, which only grows.
    #[must_use]
    pub const fn new(count: u64) -> Self {
        Self(count)
    }
}
