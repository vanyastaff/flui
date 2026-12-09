//! A [`PaintValue`] a render object holds, with the subscription that marks it
//! for paint while it is attached and its value is live (ADR-0423 §3).

use std::{cell::Cell, fmt, rc::Rc};

use flui_foundation::{ListenerCallback, panic::FirstPanic};
use flui_painting::PaintValue;
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

use crate::subscription::RenderSubscription;

/// What a render object's live values mark it through: its self-dirty
/// handle while it is attached, and the one relay every live value's
/// subscription shares, made at the first live value it subscribes.
///
/// The relay marks the object for paint behind one admission gate, which
/// [`detach`](Self::detach) closes, so an entry a cell could not withdraw
/// stays silent once the object is detached. A setter that swaps one live
/// value while the object is attached withdraws that value's entry and
/// keeps the gate open for the others.
#[derive(Default)]
pub(crate) struct PaintMarks {
    handle: Option<LocalRenderInvalidationHandle>,
    relay: Option<GatedRelay>,
}

/// A relay and the gate it checks before it marks.
struct GatedRelay {
    mark: ListenerCallback,
    open: Rc<Cell<bool>>,
}

impl fmt::Debug for PaintMarks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaintMarks")
            .field("attached", &self.handle.is_some())
            .field("relay", &self.relay.is_some())
            .finish()
    }
}

impl PaintMarks {
    /// Holds `handle` until [`detach`](Self::detach).
    pub(crate) fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.handle = Some(handle);
    }

    /// Drops the handle and closes the shared relay's gate.
    pub(crate) fn detach(&mut self) {
        self.handle = None;
        if let Some(relay) = self.relay.take() {
            relay.open.set(false);
        }
    }

    /// The shared relay, made on first use; `None` while detached.
    fn relay(&mut self) -> Option<ListenerCallback> {
        let handle = self.handle.as_ref()?;
        let relay = self.relay.get_or_insert_with(|| {
            let open = Rc::new(Cell::new(true));
            let admitted = Rc::clone(&open);
            let mark = handle.clone();
            GatedRelay {
                mark: Rc::new(move || {
                    if admitted.get() {
                        let _ = mark.request_update(RenderUpdateImpact::PAINT);
                    }
                }),
                open,
            }
        });
        Some(Rc::clone(&relay.mark))
    }
}

/// A painted value and, while its render object is attached and the value
/// is [`PaintValue::Live`], the subscription that marks the object for paint
/// when the cell notifies.
pub(crate) struct SubscribedPaintValue<T> {
    value: PaintValue<T>,
    subscription: Option<RenderSubscription>,
}

impl<T: Copy + fmt::Debug> fmt::Debug for SubscribedPaintValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubscribedPaintValue")
            .field("value", &self.value)
            .field("subscribed", &self.subscription.is_some())
            .finish()
    }
}

impl<T: Copy + PartialEq + 'static> SubscribedPaintValue<T> {
    /// `value`, not subscribed until [`attach`](Self::attach).
    pub(crate) fn new(value: PaintValue<T>) -> Self {
        Self {
            value,
            subscription: None,
        }
    }

    /// The value to paint now.
    #[inline]
    pub(crate) fn get(&self) -> T {
        self.value.get()
    }

    /// Replaces the value before the render object is attached.
    pub(crate) fn set_detached(&mut self, value: PaintValue<T>) {
        debug_assert!(
            self.subscription.is_none(),
            "BUG: a builder replaced a painted value its render object subscribed"
        );
        self.value = value;
    }

    /// Subscribes a live value to the relay of `marks`, which marks the
    /// render object for paint when its cell notifies.
    pub(crate) fn attach(&mut self, marks: &mut PaintMarks, failure: &mut FirstPanic) {
        self.close(failure);
        // A fixed value has nothing to subscribe, and asks nothing of the heap.
        let Some(source) = self.value.listenable() else {
            return;
        };
        let Some(relay) = marks.relay() else {
            return;
        };
        self.subscription = RenderSubscription::subscribe_relay(source, relay, failure);
    }

    /// Withdraws the subscription, if any.
    pub(crate) fn close(&mut self, failure: &mut FirstPanic) {
        if let Some(subscription) = self.subscription.take() {
            subscription.close(failure);
        }
    }

    /// Replaces the value: nothing when `value` paints from the same source
    /// (an equal fixed value or the same cell), otherwise the old
    /// subscription closes, the new value subscribes when `marks` is
    /// attached, and the object repaints.
    pub(crate) fn replace(
        &mut self,
        value: PaintValue<T>,
        marks: &mut PaintMarks,
    ) -> RenderUpdateImpact {
        if self.value.same_source(&value) {
            return RenderUpdateImpact::NONE;
        }
        let mut failure = FirstPanic::new();
        self.close(&mut failure);
        self.value = value;
        self.attach(marks, &mut failure);
        failure.resume();
        RenderUpdateImpact::PAINT
    }
}
