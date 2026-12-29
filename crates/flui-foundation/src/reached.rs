//! Whether a program reaches a place of its code.
use std::sync::atomic::{AtomicBool, Ordering};
/// Whether the program has come to a place.
#[derive(Debug, Default)]
pub struct Reached(AtomicBool);
impl Reached {
    /// Not yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }
    /// It is there.
    #[inline(always)]
    pub fn note(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    /// Whether it has been.
    #[inline(always)]
    pub fn is_noted(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
