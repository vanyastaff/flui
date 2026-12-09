//! The subscriptions through which a render object's [`PaintValue`]s mark it
//! for paint while it is attached and a value is live (ADR-0423 §3).
//!
//! [`PaintValue`]: flui_painting::PaintValue

use std::{fmt, rc::Rc};

use flui_foundation::{Listenable, Subscription, panic::FirstPanic};
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

/// The live sources of a render object's `N` painted values, by slot: the
/// source of slot `i`'s value when it is live.
pub(crate) type LiveSources<const N: usize> = [Option<Rc<dyn Listenable>>; N];

/// What `N` painted values of one render object mark it through: its
/// self-dirty handle while it is attached, and one subscription per source
/// its live values read.
///
/// Values that read one source, compared by its `Rc`, share one
/// subscription, held in the slot of the first of them; a source that
/// paints a control's fill, shadow colour and elevation is listened to once.
/// Each subscription's relay is its one allocation and holds a clone of the
/// handle, so an object whose values are all fixed asks the heap for nothing.
///
/// The relay needs no gate of its own: the handle addresses one attachment
/// of the node, and the owner refuses its marks once that attachment is
/// withdrawn at detach (ADR-0013). An entry a source could not withdraw
/// therefore marks nothing after the object detaches, and a reattached
/// object subscribes with relays of its new handle.
pub(crate) struct PaintSubscriptions<const N: usize> {
    handle: Option<LocalRenderInvalidationHandle>,
    /// Slot `i` holds the subscription of slot `i`'s source when no slot
    /// before it reads the same source.
    slots: [Option<Subscription>; N],
}

impl<const N: usize> Default for PaintSubscriptions<N> {
    fn default() -> Self {
        Self {
            handle: None,
            slots: std::array::from_fn(|_| None),
        }
    }
}

impl<const N: usize> fmt::Debug for PaintSubscriptions<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaintSubscriptions")
            .field("attached", &self.handle.is_some())
            .field(
                "subscribed",
                &self.slots.iter().filter(|slot| slot.is_some()).count(),
            )
            .finish()
    }
}

/// The source slot `slot` subscribes in `sources`: its own, unless a slot
/// before it reads the same one.
fn leading<const N: usize>(sources: &LiveSources<N>, slot: usize) -> Option<&Rc<dyn Listenable>> {
    let source = sources[slot].as_ref()?;
    let shared = sources[..slot]
        .iter()
        .flatten()
        .any(|earlier| Rc::ptr_eq(earlier, source));
    (!shared).then_some(source)
}

impl<const N: usize> PaintSubscriptions<N> {
    /// Holds `handle` and subscribes each source of `sources` once.
    pub(crate) fn attach(
        &mut self,
        handle: LocalRenderInvalidationHandle,
        sources: &LiveSources<N>,
        failure: &mut FirstPanic,
    ) {
        self.detach(failure);
        self.handle = Some(handle);
        for slot in 0..N {
            if let Some(source) = leading(sources, slot) {
                self.subscribe(slot, source, failure);
            }
        }
    }

    /// Drops the handle and withdraws every subscription.
    pub(crate) fn detach(&mut self, failure: &mut FirstPanic) {
        self.handle = None;
        for slot in 0..N {
            self.close(slot, failure);
        }
    }

    /// Follows a setter that changed a value's source from `before` to
    /// `after`: a slot that subscribes the same source keeps its
    /// subscription, and every other slot closes its own and, while the
    /// object is attached, subscribes the source it now leads.
    ///
    /// A source that stays but is now led by another slot, because the value
    /// that led it took another source, is subscribed again in its new slot.
    pub(crate) fn follow(
        &mut self,
        before: &LiveSources<N>,
        after: &LiveSources<N>,
        failure: &mut FirstPanic,
    ) {
        for slot in 0..N {
            let now = leading(after, slot);
            let kept = match (leading(before, slot), now) {
                (Some(was), Some(now)) => Rc::ptr_eq(was, now),
                (None, None) => true,
                _ => false,
            };
            if kept {
                continue;
            }
            self.close(slot, failure);
            if let Some(source) = now {
                self.subscribe(slot, source, failure);
            }
        }
    }

    /// Withdraws slot `slot`'s subscription, if any.
    fn close(&mut self, slot: usize, failure: &mut FirstPanic) {
        if let Some(subscription) = self.slots[slot].take() {
            failure.contain(|| subscription.detach());
        }
    }

    /// Subscribes `source` into slot `slot` while the object is attached.
    fn subscribe(&mut self, slot: usize, source: &Rc<dyn Listenable>, failure: &mut FirstPanic) {
        let Some(handle) = &self.handle else {
            return;
        };
        let mark = handle.clone();
        self.slots[slot] = failure.contain(|| {
            source.listen(Rc::new(move || {
                // Refused once the attachment is withdrawn: nothing to mark.
                let _ = mark.request_update(RenderUpdateImpact::PAINT);
            }))
        });
    }
}
