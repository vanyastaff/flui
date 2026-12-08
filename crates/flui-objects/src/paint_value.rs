//! A [`PaintValue`] a render object holds, with the subscription that marks it
//! for paint while it is attached and its value is live (ADR-0423 §3).

use std::fmt;

use flui_foundation::panic::FirstPanic;
use flui_painting::PaintValue;
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

use crate::subscription::RenderSubscription;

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

    /// Subscribes a live value to `handle`, which marks the render object
    /// for paint when its cell notifies.
    pub(crate) fn attach(
        &mut self,
        handle: Option<&LocalRenderInvalidationHandle>,
        failure: &mut FirstPanic,
    ) {
        self.close(failure);
        // A fixed value has nothing to subscribe, and asks nothing of the heap.
        let Some(source) = self.value.listenable() else {
            return;
        };
        self.subscription = RenderSubscription::subscribe(
            || Some(source),
            handle,
            RenderUpdateImpact::PAINT,
            failure,
        );
    }

    /// Withdraws the subscription, if any.
    pub(crate) fn close(&mut self, failure: &mut FirstPanic) {
        if let Some(subscription) = self.subscription.take() {
            subscription.close(failure);
        }
    }

    /// Replaces the value: nothing when `value` paints from the same source
    /// (an equal fixed value or the same cell), otherwise the old
    /// subscription closes, the new value subscribes when `handle` is
    /// attached, and the object repaints.
    pub(crate) fn replace(
        &mut self,
        value: PaintValue<T>,
        handle: Option<&LocalRenderInvalidationHandle>,
    ) -> RenderUpdateImpact {
        if self.value.same_source(&value) {
            return RenderUpdateImpact::NONE;
        }
        let mut failure = FirstPanic::new();
        self.close(&mut failure);
        self.value = value;
        self.attach(handle, &mut failure);
        failure.resume();
        RenderUpdateImpact::PAINT
    }
}
