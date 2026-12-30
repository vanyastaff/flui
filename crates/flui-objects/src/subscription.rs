//! Owned render subscriptions, including cleanup during exceptional retirement.
//!
//! # When a relay is gated
//!
//! A relay that marks its node through the node's invalidation handle marks
//! nothing once the node detaches: the owner withdraws the attachment the
//! handle addresses and refuses its marks (ADR-0013). What the handle cannot
//! see is a registration its source failed to withdraw while the node stays
//! attached, as when the node closes one source for another. So a relay is
//! gated, by an admission flag its subscription clears when it closes,
//! exactly when its source's withdrawal runs application code that may
//! panic and leave the entry registered: a painter's repaint listenable, an
//! animation, a delegate's listenable ([`RenderSubscription`]). A relay on a
//! [`PaintSource`](flui_painting::PaintSource), whose withdrawal is
//! `flui_foundation`'s own and always takes the entry, is not gated
//! (`text/live_color.rs`, `proxy/surface_paint.rs`).

use std::{cell::Cell, fmt, rc::Rc};

use flui_foundation::{Listenable, ListenerCallback, panic::FirstPanic};
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

pub(crate) struct RenderSubscription {
    source: Option<Rc<dyn Listenable>>,
    subscription: Option<flui_foundation::Subscription>,
    /// The admission gate, set false when this subscription revokes; a
    /// delivery of a registration the source could not withdraw stays
    /// silent.
    active: Rc<Cell<bool>>,
}

impl fmt::Debug for RenderSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSubscription")
            .field("revoked", &!self.active.get())
            .finish_non_exhaustive()
    }
}

impl RenderSubscription {
    /// Subscribes `impact` on `handle`'s node to the listenable `resolve`
    /// returns. Nothing is resolved without a handle.
    ///
    /// The relay marks the node itself, so a subscription asks the heap for
    /// its relay and its admission gate and nothing else.
    pub(crate) fn subscribe(
        resolve: impl FnOnce() -> Option<Rc<dyn Listenable>>,
        handle: Option<&LocalRenderInvalidationHandle>,
        impact: RenderUpdateImpact,
        failure: &mut FirstPanic,
    ) -> Option<Self> {
        let mark = handle?.clone();
        Self::subscribe_gated(resolve, failure, move |admitted| {
            Rc::new(move || {
                if admitted.get() {
                    let _ = mark.request_update(impact);
                }
            })
        })
    }

    /// Subscribes `callback` to the listenable `resolve` returns, in the
    /// one allocation of its gated relay.
    pub(crate) fn subscribe_callback(
        resolve: impl FnOnce() -> Option<Rc<dyn Listenable>>,
        callback: impl Fn() + 'static,
        failure: &mut FirstPanic,
    ) -> Option<Self> {
        Self::subscribe_gated(resolve, failure, move |admitted| {
            Rc::new(move || {
                if admitted.get() {
                    callback();
                }
            })
        })
    }

    /// Registers the relay `gated` builds around the admission gate it is
    /// given: once the enclosing owner revokes this subscription, the relay
    /// stays silent even if the source's own removal panicked before it
    /// could take the entry.
    fn subscribe_gated(
        resolve: impl FnOnce() -> Option<Rc<dyn Listenable>>,
        failure: &mut FirstPanic,
        gated: impl FnOnce(Rc<Cell<bool>>) -> ListenerCallback,
    ) -> Option<Self> {
        let source = failure.contain(resolve).flatten()?;
        let active = Rc::new(Cell::new(true));
        let relay = gated(Rc::clone(&active));
        let listened = failure.contain(|| source.listen(relay));
        let Some(subscription) = listened else {
            // A source that panics before handing out a subscription has not
            // provided a cancellation capability. Retain its opaque ownership
            // on failure.
            active.set(false);
            failure.retire(source);
            return None;
        };
        Some(Self {
            source: Some(source),
            subscription: Some(subscription),
            active,
        })
    }

    pub(crate) fn close(mut self, failure: &mut FirstPanic) {
        self.close_source(failure);
    }

    fn close_source(&mut self, failure: &mut FirstPanic) {
        self.active.set(false);
        if let Some(subscription) = self.subscription.take() {
            failure.contain(|| subscription.detach());
        }
        if let Some(source) = self.source.take() {
            // The source is held only so its later destruction stays under
            // containment: its captures may run user destructors on the way
            // out. The gate is closed, so its relay never fires again.
            failure.retire(source);
        }
    }
}

impl Drop for RenderSubscription {
    fn drop(&mut self) {
        let mut failure = FirstPanic::new();
        self.close_source(&mut failure);
        failure.resume();
    }
}
