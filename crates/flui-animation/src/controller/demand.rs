//! When a run wants its next tick.

use std::rc::Rc;
use std::time::Duration;

use super::AnimationController;

/// Tells when a run wants its next tick, where that is later than the next frame: whoever has the
/// window show the run by itself for a while knows (ADR-0641).
pub trait TickDemand {
    /// The time of the next tick the run wants, since the epoch of the presentation's clock
    /// ([`ScreenTime`](crate::ScreenTime)); `None` for the next frame.
    ///
    /// Asked once after each frame, with nothing of the registry held. The answer stands until the next
    /// frame: a run that is to go on otherwise before then asks for a frame.
    fn next_tick_at(&self) -> Option<Duration>;
}

impl AnimationController {
    /// Has `demand` tell when each run of this controller wants its next tick; `None` for each frame,
    /// as it is at first. It is asked after the next frame. A frame that comes sooner than it said, for
    /// another reason, ticks the run as any does.
    pub fn set_tick_demand(&self, demand: Option<Rc<dyn TickDemand>>) {
        let before = std::mem::replace(&mut self.inner.borrow_mut().demand, demand);
        // Its drop may be another's code.
        drop(before);
    }

    /// Who tells when the run wants its next tick; `None` where it wants the next frame, as it does
    /// where a rate to come is to be taken up by a tick.
    pub(crate) fn tick_demand(&self) -> Option<Rc<dyn TickDemand>> {
        let inner = self.inner.borrow();
        (inner
            .demand
            .as_ref()
            .filter(|_| inner.pending_rate.is_none()))
        .map(Rc::clone)
    }
}
