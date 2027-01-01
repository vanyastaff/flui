//! When the runs of a registry want their next tick.

use std::time::Duration;

use super::Vsync;

/// When the running controllers of a [`Vsync`] want their next tick.
///
/// The order is that of need: of two controllers the greater answer serves both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextTick {
    /// Nothing runs.
    Never,
    /// At this time since the epoch of the presentation's clock, and with any frame before it: until
    /// then the window shows each run by itself ([`TickDemand`](crate::TickDemand)).
    At(Duration),
    /// With the next frame, which a run asks for.
    NextFrame,
}

impl NextTick {
    /// The sooner of the two.
    #[must_use]
    pub fn sooner(self, other: Self) -> Self {
        match (self, other) {
            (Self::NextFrame, _) | (_, Self::NextFrame) => Self::NextFrame,
            (Self::At(a), Self::At(b)) => Self::At(a.min(b)),
            (Self::Never, next) | (next, Self::Never) => next,
        }
    }
}

impl Vsync {
    /// When the running controllers here and below want their next tick, which is when a presentation
    /// is to ask for a frame. Nothing under a muted registry wants one.
    ///
    /// Answers [`NextTick::Never`] exactly where [`has_running`](Self::has_running) answers `false`,
    /// at its cost and that of each [`TickDemand`](crate::TickDemand).
    #[must_use]
    pub fn next_tick(&self) -> NextTick {
        if !self.has_running() {
            return NextTick::Never;
        }
        let inner = self.inner.borrow();
        let mut next = NextTick::Never;
        for registered in inner.controllers.values() {
            next = next.sooner(registered.controller.next_tick());
            if next == NextTick::NextFrame {
                return next;
            }
        }
        for registered in &inner.children {
            next = next.sooner(registered.child.next_tick());
            if next == NextTick::NextFrame {
                return next;
            }
        }
        next
    }
}
