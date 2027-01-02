//! A payload that is read only where its kind is marked as recorded (ADR-0594).

use flui_foundation::reached::ReachedFlag;

/// A kind of value whose recording is marked.
pub trait MarkedKind {
    /// The kind's own mark: whether this program ever records one.
    fn mark() -> &'static ReachedFlag;
}

/// A payload as its list holds it.
///
/// [`new`](Self::new) marks the kind and [`read`](Self::read) asks for the
/// mark, and no reader in the crate has another way to the payload; copying,
/// dropping and printing one do not ask. A program that records no
/// payload of a kind holds, under whole-program optimisation, none of the code
/// that is handed what `read` answers.
#[derive(Debug, Clone)]
pub struct RecordedPayload<T>(T);

impl<T: MarkedKind> RecordedPayload<T> {
    /// Holds a payload being recorded.
    pub(super) fn new(payload: T) -> Self {
        T::mark().mark();
        Self(payload)
    }

    /// The payload.
    #[inline]
    pub(crate) fn read(&self) -> &T {
        T::mark().expect_marked();
        &self.0
    }
}
