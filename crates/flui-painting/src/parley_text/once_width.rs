//! A width found once, in the room of the width.

use std::sync::atomic::{AtomicU32, Ordering};

/// A `OnceLock<f32>` in four bytes, where that takes eight: every text a page holds has one.
///
/// It is not known while it is no number, which no width is. Two threads that ask it at once may both
/// find it, so what finds it answers the same each time.
#[derive(Debug)]
pub(super) struct OnceWidth(AtomicU32);

impl OnceWidth {
    /// One that nothing has asked for.
    pub(super) const fn new() -> Self {
        Self::known(f32::NAN)
    }

    pub(super) const fn known(width: f32) -> Self {
        Self(AtomicU32::new(width.to_bits()))
    }

    /// The width, from `find` the first time.
    pub(super) fn get_or_init(&self, find: impl FnOnce() -> f32) -> f32 {
        // Relaxed: the word is the whole answer, and nothing else is read by it.
        let known = f32::from_bits(self.0.load(Ordering::Relaxed));
        if !known.is_nan() {
            return known;
        }
        let found = find();
        self.0.store(found.to_bits(), Ordering::Relaxed);
        found
    }
}

impl Clone for OnceWidth {
    fn clone(&self) -> Self {
        Self(AtomicU32::new(self.0.load(Ordering::Relaxed)))
    }
}

#[cfg(test)]
mod tests {
    use super::OnceWidth;

    #[test]
    fn a_width_is_found_once_and_a_copy_has_it() {
        for width in [0.0, 12.5] {
            let once = OnceWidth::new();
            let copied_before = once.clone();
            assert_eq!(once.get_or_init(|| width), width);
            let asked_again = || unreachable!("{width} is known");
            let copy = once.clone();
            assert_eq!(once.get_or_init(asked_again), width);
            assert_eq!(copy.get_or_init(asked_again), width);
            assert_eq!(OnceWidth::known(width).get_or_init(asked_again), width);
            assert_eq!(copied_before.get_or_init(|| 3.0), 3.0);
        }
    }
}
