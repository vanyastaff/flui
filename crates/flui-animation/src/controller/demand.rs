//! When a run wants its next tick.

use std::rc::Rc;
use std::time::Duration;

use super::AnimationController;
use crate::NextTick;

/// Tells when a run wants its next tick, where that is later than the next frame: whoever has the
/// window show the run by itself for a while knows (ADR-0640).
pub trait TickDemand {
    /// The time of the next tick the run wants, since the epoch of the presentation's clock
    /// ([`ScreenTime`](crate::ScreenTime)); `None` for the next frame.
    ///
    /// Asked after each tick, and again until the next one, while the registry walks its controllers:
    /// it answers from what is known, and starts, stops and registers nothing.
    fn next_tick_at(&self) -> Option<Duration>;
}

impl AnimationController {
    /// Has `demand` tell when each run of this controller wants its next tick; `None` for each frame,
    /// as it is at first. A frame that comes sooner, for another reason, ticks the run as any does.
    pub fn set_tick_demand(&self, demand: Option<Rc<dyn TickDemand>>) {
        let before = std::mem::replace(&mut self.inner.borrow_mut().demand, demand);
        // Its drop may be another's code.
        drop(before);
    }

    /// When the run wants its next tick; [`NextTick::Never`] where the registry is not to tick it on.
    pub(crate) fn next_tick(&self) -> NextTick {
        if !self.walk_probe().live_running {
            return NextTick::Never;
        }
        let demand = {
            let inner = self.inner.borrow();
            // A rate to come is taken up by a tick.
            (inner
                .demand
                .as_ref()
                .filter(|_| inner.pending_rate.is_none()))
            .map(Rc::clone)
        };
        demand
            .and_then(|demand| demand.next_tick_at())
            .map_or(NextTick::NextFrame, NextTick::At)
    }
}
