//! Owned render subscriptions, including cleanup during exceptional retirement.

use std::{cell::Cell, fmt, rc::Rc};

use flui_foundation::{Listenable, ListenerCallback, panic::FirstPanic};
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

pub(crate) struct RenderSubscription {
    source: Option<Rc<dyn Listenable>>,
    subscription: Option<flui_foundation::Subscription>,
    /// The admission gate this subscription owns, set false when it revokes;
    /// a delivery of a registration the source could not withdraw stays
    /// silent. `None` for a relay whose gate its caller owns
    /// ([`subscribe_relay`](Self::subscribe_relay)).
    active: Option<Rc<Cell<bool>>>,
}

impl fmt::Debug for RenderSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderSubscription")
            .field("revoked", &self.subscription.is_none())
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

    /// Subscribes a relay its caller built and gates: one relay may serve
    /// several subscriptions, and closing this one withdraws its entry and
    /// leaves the gate to the caller. An entry the source could not withdraw
    /// keeps delivering until the caller closes the gate.
    pub(crate) fn subscribe_relay(
        source: Rc<dyn Listenable>,
        relay: ListenerCallback,
        failure: &mut FirstPanic,
    ) -> Option<Self> {
        Self::register(source, relay, None, failure)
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
        Self::register(source, relay, Some(active), failure)
    }

    fn register(
        source: Rc<dyn Listenable>,
        relay: ListenerCallback,
        active: Option<Rc<Cell<bool>>>,
        failure: &mut FirstPanic,
    ) -> Option<Self> {
        let listened = failure.contain(|| source.listen(relay));
        let Some(subscription) = listened else {
            // A source that panics before handing out a subscription has not
            // provided a cancellation capability. Retain its opaque ownership
            // on failure.
            if let Some(active) = active {
                active.set(false);
            }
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
        if let Some(active) = &self.active {
            active.set(false);
        }
        if let Some(subscription) = self.subscription.take() {
            failure.contain(|| subscription.detach());
        }
        if let Some(source) = self.source.take() {
            // The source is held only so its later destruction stays under
            // containment: its captures may run user destructors on the way
            // out. An owned gate is closed, so its relay never fires again.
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
