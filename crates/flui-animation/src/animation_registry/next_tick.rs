//! When the runs of a registry want their next tick.

use std::rc::Rc;
use std::time::Duration;

use smallvec::SmallVec;

use super::AnimationRegistry;
use crate::TickDemand;

/// Who speaks for the runs of a registry: most often one list that coasts, or none.
type Demands = SmallVec<[Rc<dyn TickDemand>; 2]>;

/// When the running controllers of an [`AnimationRegistry`] want their next tick.
///
/// The order is that of need: of two controllers the greater answer serves both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NextTick {
    /// Nothing runs.
    Never,
    /// At this time since the epoch of the presentation's clock, and with any frame before it: until
    /// then the window shows each run by itself ([`TickDemand`]).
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

impl AnimationRegistry {
    /// When the running controllers here and below want their next tick, which is when a presentation
    /// is to ask for a frame. Nothing under a muted registry wants one.
    ///
    /// Answers [`NextTick::Never`] where [`has_running`](Self::has_running) answers `false`. Each
    /// [`TickDemand`] is asked once the registry is let go, so it may be anybody's code: a presentation
    /// asks after a tick and keeps the answer until the next one.
    #[must_use]
    pub fn next_tick(&self) -> NextTick {
        if !self.has_running() {
            return NextTick::Never;
        }
        let mut demands = Demands::new();
        if !self.gather_demands(&mut demands) {
            return NextTick::NextFrame;
        }
        let mut next = NextTick::Never;
        for demand in &demands {
            next = next.sooner(
                demand
                    .next_tick_at()
                    .map_or(NextTick::NextFrame, NextTick::At),
            );
            if next == NextTick::NextFrame {
                break;
            }
        }
        next
    }

    /// Adds who speaks for each running controller here and below; `false` once one has nobody, which
    /// therefore wants the next frame.
    fn gather_demands(&self, into: &mut Demands) -> bool {
        if !self.has_running() {
            return true;
        }
        let inner = self.inner.borrow();
        for &(slot, key) in inner.active_slots.as_slice() {
            let Some(registered) = inner.controller(slot, key) else {
                continue;
            };
            if registered.controller.walk_probe().live_running {
                let Some(demand) = registered.controller.tick_demand() else {
                    return false;
                };
                into.push(demand);
            }
        }
        (inner.children.iter()).all(|registered| registered.child.gather_demands(into))
    }
}
