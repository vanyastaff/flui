//! [`LastBuild`]: the build pass an element last built in.
//!
//! A pass asks two things of an element: whether this is its first build of the pass, and whether
//! its one free re-entry is spent. The answers stand in the element's own node, so a pass keeps no
//! table of what it built, and the next one forgets them all by taking another number.

use std::cell::Cell;

/// The number of one build pass of an owner. Always even: [`LastBuild`] keeps a bit of its own
/// beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BuildPassNumber(u32);

impl BuildPassNumber {
    /// The first pass of an owner. Zero is no pass: an element that has not built holds it.
    pub(crate) const FIRST: Self = Self(2);

    /// Makes this the number of the pass after it.
    ///
    /// The numbers come round after 2^31 - 1 passes. An element that has not built for exactly that
    /// long is then taken for one that built in this pass: a report counts it once too few, and its
    /// next landing in the inbox spends its free re-entry.
    pub(crate) fn start_next(&mut self) {
        *self = match self.0.wrapping_add(2) {
            0 => Self::FIRST,
            next => Self(next),
        };
    }
}

/// The pass an element last completed a build in, and whether it has since been re-entered.
#[derive(Debug, Default)]
pub(crate) struct LastBuild(Cell<u32>);

impl LastBuild {
    const REENTERED: u32 = 1;

    /// The element completed a build in `pass`. Whether it was its first there.
    pub(crate) fn record(&self, pass: BuildPassNumber) -> bool {
        let first = self.0.get() & !Self::REENTERED != pass.0;
        if first {
            self.0.set(pass.0);
        }
        first
    }

    /// The element is to build in `pass`, and was not waiting to. Whether that is charged: its
    /// first build of the pass is free, and so is the first one after that.
    pub(crate) fn charges(&self, pass: BuildPassNumber) -> bool {
        // Marking a stamp of an earlier pass changes nothing: it is no pass, marked or not.
        self.0.replace(self.0.get() | Self::REENTERED) == pass.0 | Self::REENTERED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_build_and_one_reentry_of_a_pass_are_free() {
        let element = LastBuild::default();
        let mut pass = BuildPassNumber::FIRST;
        for _ in 0..2 {
            assert!(!element.charges(pass), "it has not built in the pass");
            assert!(element.record(pass));
            assert!(!element.charges(pass), "the free re-entry");
            assert!(!element.record(pass));
            assert!(element.charges(pass));
            assert!(!element.record(pass), "a charged build is no first one");
            assert!(element.charges(pass));
            pass.start_next();
        }
    }

    #[test]
    fn a_pass_is_never_the_number_of_an_element_that_has_not_built() {
        let mut pass = BuildPassNumber(u32::MAX - 1);
        pass.start_next();
        assert_eq!(pass, BuildPassNumber::FIRST);
        assert!(LastBuild::default().record(pass));
    }
}
