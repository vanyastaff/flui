//! One owner-local alpha sample shared by box and sliver opacity producers.

use std::cell::Cell;

use flui_rendering::{
    RenderUpdateImpact,
    pipeline::LocalRenderInvalidationHandle,
    traits::{PaintEffects, PaintOpacity},
};

pub(crate) struct OpacitySample {
    generation: Cell<u64>,
    alpha: Cell<PaintOpacity>,
}

impl OpacitySample {
    pub(crate) fn new(value: f64) -> Self {
        Self {
            generation: Cell::new(0),
            alpha: Cell::new(PaintOpacity::new(value)),
        }
    }

    pub(crate) fn get(&self) -> f64 {
        self.alpha.get().alpha()
    }

    /// The group a producer at this sample states.
    pub(crate) fn group(&self) -> PaintOpacity {
        self.alpha.get()
    }

    /// Whether a producer of an alpha pushes a layer for `group`: at the identity it paints its
    /// child without one, and hidden it does not paint.
    pub(crate) fn is_layered(group: PaintOpacity) -> bool {
        !group.composite().is_identity() && !group.composite().is_hidden()
    }

    /// The effects of a producer that states `group`.
    pub(crate) fn effects(group: PaintOpacity) -> PaintEffects {
        if Self::is_layered(group) {
            PaintEffects::NONE.with_opacity(group)
        } else {
            PaintEffects::NONE
        }
    }

    pub(crate) fn sample(
        &self,
        read: impl FnOnce() -> f64,
        handle: &LocalRenderInvalidationHandle,
    ) -> bool {
        let Some(generation) = self.generation.get().checked_add(1) else {
            return false;
        };
        self.generation.set(generation);
        let alpha = PaintOpacity::new(read());
        if self.generation.get() != generation {
            return false;
        }
        let old = self.alpha.replace(alpha);
        if old == alpha {
            return false;
        }
        // Paint sees the accepted sample even if the wake fails or reenters.
        // The owner retains all owed phases in one admission before that wake.
        let mut impact = if old.composite().is_hidden() == alpha.composite().is_hidden() {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        };
        if Self::is_layered(old) != Self::is_layered(alpha) {
            impact |= RenderUpdateImpact::PAINT;
        }
        handle.request_update(impact).is_ok()
    }
}
