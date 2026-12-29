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
/// The relays are not gated (the rule is in `subscription.rs`): every source
/// is a `PaintSource`, whose withdrawal always takes the entry, and the
/// handle's attachment refuses a mark once the object detaches.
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
    /// A slot is kept only while it holds the subscription it leads: one an
    /// earlier `listen` left empty by panicking is subscribed again.
    pub(crate) fn follow(
        &mut self,
        before: &LiveSources<N>,
        after: &LiveSources<N>,
        failure: &mut FirstPanic,
    ) {
        for slot in 0..N {
            let now = leading(after, slot);
            let kept = match (leading(before, slot), now) {
                (Some(was), Some(now)) => {
                    Rc::ptr_eq(was, now) && (self.handle.is_none() || self.slots[slot].is_some())
                }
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use flui_foundation::{ListenerCallback, ListenerObserver};
    use flui_rendering::pipeline::PipelineOwner;
    use flui_rendering::protocol::BoxProtocol;

    use super::*;

    /// A listenable whose `listen` panics while `refusing` is set and
    /// otherwise counts the listeners it holds.
    #[derive(Default)]
    struct Refusing {
        refusing: Cell<bool>,
        changed: flui_foundation::ChangeNotifier,
    }

    impl Listenable for Refusing {
        fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
            assert!(!self.refusing.get(), "the source refuses");
            self.changed.listen_with_recovery(relay)
        }

        fn listen(&self, listener: ListenerCallback) -> Subscription {
            assert!(!self.refusing.get(), "the source refuses");
            self.changed.listen(listener)
        }
    }

    /// A slot whose `listen` panicked holds no subscription; the next
    /// `follow` that keeps its source subscribes it again, rather than
    /// taking the same source for a kept subscription.
    ///
    /// Red-check: keep a slot on its source alone, and the source is left
    /// with no listener for as long as it stays.
    /// ```diff
    /// src/paint_subscriptions.rs
    /// -                    Rc::ptr_eq(was, now) && (self.handle.is_none() || self.slots[slot].is_some())
    /// +                    Rc::ptr_eq(was, now)
    /// ```
    #[test]
    fn a_slot_whose_listen_panicked_is_subscribed_by_the_next_follow() {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let anchor = owner.insert(Box::new(crate::RenderColoredBox::red(10.0, 10.0))
            as Box<dyn flui_rendering::traits::RenderObject<BoxProtocol>>);
        let handle = owner
            .local_render_invalidation_handle(anchor)
            .expect("live anchor");
        let refusing = Rc::new(Refusing::default());
        let other = Rc::new(Refusing::default());
        let source: Rc<dyn Listenable> = Rc::clone(&refusing) as Rc<dyn Listenable>;
        let other_source: Rc<dyn Listenable> = Rc::clone(&other) as Rc<dyn Listenable>;

        let mut subscriptions = PaintSubscriptions::<2>::default();
        refusing.refusing.set(true);
        let mut failure = FirstPanic::new();
        subscriptions.attach(handle, &[Some(Rc::clone(&source)), None], &mut failure);
        let payload = failure.into_payload().expect("the refused listen panicked");
        flui_foundation::panic::discard_payload(payload);
        assert_eq!(refusing.changed.len(), 0);

        // The second value takes another source; the first keeps its own.
        refusing.refusing.set(false);
        let mut failure = FirstPanic::new();
        subscriptions.follow(
            &[Some(Rc::clone(&source)), None],
            &[Some(Rc::clone(&source)), Some(Rc::clone(&other_source))],
            &mut failure,
        );
        failure.resume();
        assert_eq!(
            [refusing.changed.len(), other.changed.len()],
            [1, 1],
            "the slot the panic left empty is subscribed again"
        );
    }
}
