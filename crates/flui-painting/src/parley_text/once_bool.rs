//! A yes or no found the first time it is asked.

use std::sync::atomic::{AtomicU8, Ordering};

/// What a [`OnceBool`] holds before it is asked.
const NOT_ASKED: u8 = 2;

/// A `OnceLock<bool>` in one byte, where that takes eight: every text a page holds has a few.
///
/// Two threads that ask it at once may both find the answer, so what finds it answers the same
/// each time.
#[derive(Debug)]
pub(super) struct OnceBool(AtomicU8);

impl OnceBool {
    pub(super) const fn new() -> Self {
        Self(AtomicU8::new(NOT_ASKED))
    }

    /// The answer, from `find` the first time.
    pub(super) fn get_or_init(&self, find: impl FnOnce() -> bool) -> bool {
        // Relaxed: the byte is the whole answer, and nothing else is read by it.
        let known = self.0.load(Ordering::Relaxed);
        if known != NOT_ASKED {
            return known == 1;
        }
        let found = find();
        self.0.store(u8::from(found), Ordering::Relaxed);
        found
    }
}

impl Default for OnceBool {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for OnceBool {
    fn clone(&self) -> Self {
        Self(AtomicU8::new(self.0.load(Ordering::Relaxed)))
    }
}

#[cfg(test)]
mod tests {
    use super::OnceBool;

    #[test]
    fn an_answer_is_found_once_and_a_copy_has_it() {
        for answer in [false, true] {
            let once = OnceBool::new();
            assert_eq!(once.get_or_init(|| answer), answer);
            let asked_again = || unreachable!("{answer} is known");
            let copy = once.clone();
            assert_eq!(once.get_or_init(asked_again), answer);
            assert_eq!(copy.get_or_init(asked_again), answer);
        }
    }
}
