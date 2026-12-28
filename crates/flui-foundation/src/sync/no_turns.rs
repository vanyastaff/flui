//! A build no test explores: a thread goes on without asking for its turn
//! (`turns.rs` stands here with the `testing` feature).

/// A thread of an explored run, which this build has none of.
#[derive(Clone, Debug)]
pub(super) enum Task {}

/// The turns of such a thread.
pub(super) enum Turns {}

impl Task {
    pub(super) const fn beside_current(_name: &str) -> Option<Self> {
        None
    }

    pub(super) fn begin(self) -> Turns {
        match self {}
    }

    pub(super) fn never_began(&self) {
        match *self {}
    }

    pub(super) fn await_end(&self) {
        match *self {}
    }
}

#[inline]
pub(super) const fn step() {}

#[inline]
pub(super) const fn spin() {}

#[inline]
pub(super) fn take<G>(_attempt: impl FnMut() -> Option<G>) -> Option<G> {
    None
}

#[inline]
pub(super) const fn is_explored() -> bool {
    false
}

#[inline]
pub(super) fn wait(_condition: usize, _is_free: impl Fn() -> bool) {}

#[inline]
pub(super) const fn notify(_condition: usize) -> Option<usize> {
    None
}
