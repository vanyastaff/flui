//! Who macOS says listens to a window's tree, and the adapter a bridge
//! replaces to end the tree when nobody it names does.
//!
//! macOS names two assistive technologies a process can watch, VoiceOver and
//! Switch Control (`NSWorkspace`'s `voiceOverEnabled` and
//! `switchControlEnabled`, both observable by key-value observing). An AX
//! client of another kind (Accessibility Inspector, an automation tool)
//! shows in neither.
//!
//! `accesskit_macos` has no deactivation: an adapter that answered a client
//! keeps that tree and never asks for one again. So the tree ends as it does
//! on Windows. When neither named technology runs, the bridge replaces its
//! adapter with one no client asked yet, then deactivates; the next client's
//! question starts the tree again. Pure Rust, so its rules run on every host.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use flui_foundation::panic::FirstPanic;

use crate::accessibility::bridge::BridgeShared;

/// How long a bridge whose adapter was in use waits before it reads who
/// listens again, and a detached adapter AppKit was inside waits before it
/// is dropped.
pub(crate) const BUSY_RETRY: Duration = Duration::from_millis(250);

/// The activations a bridge had begun when a change of the listeners was
/// first read: a read put off from that change ends no tree a client started
/// since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChangeMark(u64);

impl ChangeMark {
    /// The mark of a change read now.
    fn now(shared: &BridgeShared) -> Self {
        Self(shared.activations_begun())
    }
}

/// Drop `adapter`, which a window let go of while the adapter's activation
/// ran, unless that activation still runs on this thread: then it is handed
/// back, to be offered again after [`BUSY_RETRY`]. A nested run loop inside
/// the activation runs later turns while AppKit is still inside the adapter.
pub(crate) fn drop_unless_inside<A>(adapter: A, shared: &BridgeShared) -> Option<A> {
    if shared.activating_here() {
        Some(adapter)
    } else {
        drop(adapter);
        None
    }
}

/// The assistive technologies macOS says run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NamedListeners {
    /// `NSWorkspace.voiceOverEnabled`.
    pub(crate) voice_over: bool,
    /// `NSWorkspace.switchControlEnabled`.
    pub(crate) switch_control: bool,
}

impl NamedListeners {
    /// Neither runs.
    #[cfg(test)]
    pub(crate) const NONE: Self = Self {
        voice_over: false,
        switch_control: false,
    };

    /// Whether either runs.
    fn any(self) -> bool {
        self.voice_over || self.switch_control
    }
}

/// What a change of the named listeners did to a bridge's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a busy bridge is asked again"]
pub(crate) enum TreeEnd {
    /// The tree ended, and an adapter no client asked waits for the next one.
    Ended,
    /// A named technology still runs: the tree stays.
    Listened,
    /// The root builds no tree: there is none to end.
    NotStarted,
    /// The window let go of its bridge.
    Detached,
    /// The adapter is in use on this thread, by its activation or a call
    /// through the bridge: read again once that returns, for the change the
    /// mark names.
    Busy(ChangeMark),
    /// A read put off from a change found a client that asked since: the
    /// tree it started stays until the next change.
    Superseded,
}

impl TreeEnd {
    /// When the bridge reads who listens again, and for which change: after
    /// [`BUSY_RETRY`] for a busy one, and never for the others, whose answer
    /// stands until the next change.
    pub(crate) fn asks_again(self) -> Option<ReadAgain> {
        match self {
            Self::Busy(mark) => Some(ReadAgain {
                after: BUSY_RETRY,
                mark,
            }),
            Self::Ended | Self::Listened | Self::NotStarted | Self::Detached | Self::Superseded => {
                None
            }
        }
    }
}

/// A read of who listens that a busy bridge put off: when it is due, and the
/// change it reads for, which travel together so a read put off never loses
/// its change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReadAgain {
    pub(crate) after: Duration,
    mark: ChangeMark,
}

/// The adapter, `A`, of one window's bridge, which the tree's end replaces,
/// and the focus a new adapter starts from.
pub(crate) struct AdapterSlot<A> {
    adapter: RefCell<Option<A>>,
    /// Whether the view is in the key window, as last told.
    focused: Cell<bool>,
    /// The window let go of the bridge: no adapter is put back or made, and
    /// every later call through a still-live `Rc` clone does nothing.
    detached: Cell<bool>,
}

impl<A> AdapterSlot<A> {
    /// The bridge's first adapter, made for a view that is not in the key
    /// window.
    pub(crate) fn new(adapter: A) -> Self {
        Self {
            adapter: RefCell::new(Some(adapter)),
            focused: Cell::new(false),
            detached: Cell::new(false),
        }
    }

    /// `change` on the adapter, unless the bridge is detached or a call on
    /// this thread already holds the adapter.
    pub(crate) fn with<R>(&self, change: impl FnOnce(&mut A) -> R) -> Option<R> {
        if self.detached.get() {
            return None;
        }
        let mut adapter = self.adapter.try_borrow_mut().ok()?;
        adapter.as_mut().map(change)
    }

    /// The view's key-window state is `focused`: a new adapter starts from it.
    pub(crate) fn set_focused(&self, focused: bool) {
        self.focused.set(focused);
    }

    /// Let go of the adapter for good. It drops now, unless the adapter's
    /// activation runs on this thread (the window closed from the root's
    /// listener): AppKit is inside the adapter then, so it goes to `inside`,
    /// which drops it once that call returned. While a call through the
    /// bridge holds it, it drops with the bridge, since no change of the
    /// listeners makes or takes one after a detach. Idempotent.
    pub(crate) fn detach(&self, shared: &BridgeShared, inside: impl FnOnce(A)) {
        self.detached.set(true);
        let adapter = self
            .adapter
            .try_borrow_mut()
            .ok()
            .and_then(|mut adapter| adapter.take());
        match adapter {
            Some(adapter) if shared.activating_here() => inside(adapter),
            adapter => drop(adapter),
        }
    }

    /// macOS says `listeners` run. With neither, while the root may be
    /// building a tree (`BridgeShared::may_hold_a_tree`, which counts an
    /// activation whose listener panicked), the tree of `shared` ends: the
    /// asked adapter is retired, `unasked` makes the one the next client
    /// asks, from the focus last told, and only then is the bridge
    /// deactivated, so a composition root whose listener panics still leaves
    /// a bridge that answers the next client.
    ///
    /// The asked adapter drops before the next one is made, since a view
    /// takes one subclassing adapter at a time. Nothing is replaced while the
    /// adapter is in use on this thread, by its activation or a call through
    /// the bridge: AppKit or the bridge is inside the adapter then, and
    /// dropping it would free state the call still uses. The answer is then
    /// [`TreeEnd::Busy`], with the mark [`read_again`](Self::read_again)
    /// takes.
    ///
    /// With nothing to end, a slot an earlier end left empty (its adapter
    /// could not be made) takes one now, so the next client's question finds
    /// an adapter.
    ///
    /// # Panics
    /// Resumes the first panic of the asked adapter's drop, of `unasked` and
    /// of the composition root's listener, once all three ran: an adapter that
    /// could not be made leaves the slot empty, and the bridge is deactivated
    /// anyway, so the root still stops building the tree. Nothing reads
    /// again after a panic: what it left waits for the next change.
    pub(crate) fn listeners_changed(
        &self,
        shared: &BridgeShared,
        listeners: NamedListeners,
        unasked: impl FnOnce(bool) -> A,
    ) -> TreeEnd {
        self.read_again(shared, listeners, ChangeMark::now(shared), unasked)
    }

    /// The host's entry for what it heard: a change of the named listeners,
    /// or, with `again`, the read a busy bridge put off.
    ///
    /// # Panics
    /// As [`listeners_changed`](Self::listeners_changed).
    pub(crate) fn heard(
        &self,
        shared: &BridgeShared,
        listeners: NamedListeners,
        again: Option<ReadAgain>,
        unasked: impl FnOnce(bool) -> A,
    ) -> TreeEnd {
        match again {
            None => self.listeners_changed(shared, listeners, unasked),
            Some(again) => self.read_again(shared, listeners, again.mark, unasked),
        }
    }

    /// [`listeners_changed`](Self::listeners_changed) for a read put off
    /// from the change `mark` names: a client that asked since that change
    /// started a tree of its own, which stays ([`TreeEnd::Superseded`]).
    ///
    /// # Panics
    /// As [`listeners_changed`](Self::listeners_changed).
    pub(crate) fn read_again(
        &self,
        shared: &BridgeShared,
        listeners: NamedListeners,
        mark: ChangeMark,
        unasked: impl FnOnce(bool) -> A,
    ) -> TreeEnd {
        if self.detached.get() {
            return TreeEnd::Detached;
        }
        let nothing_to_end = if listeners.any() {
            Some(TreeEnd::Listened)
        } else if ChangeMark::now(shared) != mark {
            Some(TreeEnd::Superseded)
        } else if !shared.may_hold_a_tree() {
            Some(TreeEnd::NotStarted)
        } else {
            None
        };
        if let Some(answer) = nothing_to_end {
            self.refill(unasked);
            return answer;
        }
        if shared.activating_here() {
            return TreeEnd::Busy(mark);
        }
        let Ok(mut slot) = self.adapter.try_borrow_mut() else {
            return TreeEnd::Busy(mark);
        };
        let asked = slot.take();
        drop(slot);
        let mut failure = FirstPanic::new();
        failure.retire(asked);
        let focused = self.focused.get();
        if let Some(adapter) = failure.contain(|| unasked(focused))
            && !self.detached.get()
        {
            *self.adapter.borrow_mut() = Some(adapter);
        }
        failure.contain(|| shared.deactivate());
        failure.resume();
        TreeEnd::Ended
    }

    /// Put the adapter `unasked` makes in a slot an earlier end left empty.
    ///
    /// # Panics
    /// Resumes a panic of `unasked`; the slot stays empty.
    fn refill(&self, unasked: impl FnOnce(bool) -> A) {
        if !self.adapter.try_borrow().is_ok_and(|slot| slot.is_none()) {
            return;
        }
        let mut failure = FirstPanic::new();
        let focused = self.focused.get();
        if let Some(adapter) = failure.contain(|| unasked(focused))
            && !self.detached.get()
        {
            // The slot was empty and unborrowed above, and the factory makes
            // an adapter without a call on this slot, so no borrow is held.
            *self.adapter.borrow_mut() = Some(adapter);
        }
        failure.resume();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};
    use std::sync::Arc;

    use accesskit::ActivationHandler as _;
    use flui_foundation::sync::CrossThreadMutex;

    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{AdapterSlot, BUSY_RETRY, NamedListeners, TreeEnd};
    use crate::accessibility::bridge::{Activation, BridgeShared};

    /// What the adapters of one bridge did, in order.
    type Log = Rc<RefCell<Vec<String>>>;

    /// An adapter that records its making and its drop, and panics as it
    /// drops when made to.
    struct Recorded {
        number: usize,
        focused: bool,
        log: Log,
        panics_as_it_drops: bool,
    }

    impl Drop for Recorded {
        fn drop(&mut self) {
            self.log.borrow_mut().push(format!("drop {}", self.number));
            assert!(!self.panics_as_it_drops, "the subclass would not come off");
        }
    }

    /// The adapters of one bridge, numbered as they are made.
    struct Adapters {
        made: usize,
        log: Log,
    }

    impl Adapters {
        fn new() -> Rc<RefCell<Self>> {
            Rc::new(RefCell::new(Self {
                made: 0,
                log: Log::default(),
            }))
        }

        fn make(this: &Rc<RefCell<Self>>) -> Recorded {
            Self::make_focused(this, false)
        }

        fn make_focused(this: &Rc<RefCell<Self>>, focused: bool) -> Recorded {
            let mut adapters = this.borrow_mut();
            adapters.made += 1;
            let number = adapters.made;
            adapters.log.borrow_mut().push(format!("make {number}"));
            Recorded {
                number,
                focused,
                log: Rc::clone(&adapters.log),
                panics_as_it_drops: false,
            }
        }

        fn log(this: &Rc<RefCell<Self>>) -> Vec<String> {
            this.borrow().log.borrow().clone()
        }
    }

    /// What the composition root heard, in order.
    type Heard = Arc<CrossThreadMutex<Vec<bool>>>;

    /// A bridge over its first adapter, and what its composition root heard.
    fn bridge(
        adapters: &Rc<RefCell<Adapters>>,
    ) -> (Arc<BridgeShared>, AdapterSlot<Recorded>, Heard) {
        let shared = Arc::new(BridgeShared::new());
        let heard = Heard::default();
        let log = Arc::clone(&heard);
        shared.set_activation_listener(Arc::new(move |active| log.lock().push(active)));
        (shared, AdapterSlot::new(Adapters::make(adapters)), heard)
    }

    /// A client asks the bridge's adapter for the tree.
    fn ask(shared: &Arc<BridgeShared>) {
        drop(Activation(Arc::clone(shared)).request_initial_tree());
    }

    /// The payload's text, for a panic raised with a literal or a format.
    fn text(payload: &(dyn std::any::Any + Send)) -> &str {
        payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("")
    }

    /// The tree a client asked for ends when neither named technology runs,
    /// and the next client starts it again. Red-check: leave the asked adapter
    /// in place while the next is made (it goes after the next one).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        let asked = slot.take();
    /// +        let asked: Option<A> = None;
    /// ```
    /// Or leave out the deactivation (the root goes on building the tree).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        failure.contain(|| shared.deactivate());
    /// ```
    #[test]
    fn the_tree_ends_when_no_named_technology_runs_and_starts_again() {
        let adapters = Adapters::new();
        let (shared, slot, heard) = bridge(&adapters);
        for round in 1..=2 {
            ask(&shared);
            assert!(shared.is_active(), "round {round}: the tree runs");
            let end = slot.listeners_changed(&shared, NamedListeners::NONE, |focused| {
                Adapters::make_focused(&adapters, focused)
            });
            assert_eq!(end, TreeEnd::Ended, "round {round}");
            assert!(!shared.is_active(), "round {round}: the tree ended");
        }
        assert_eq!(*heard.lock(), [true, false, true, false]);
        assert_eq!(
            Adapters::log(&adapters),
            ["make 1", "drop 1", "make 2", "drop 2", "make 3"],
            "each asked adapter goes before the next is made"
        );
    }

    /// A slot no focus was told for makes its next adapter unfocused, as a
    /// window opens before it becomes key. Red-check: start the slot
    /// focused.
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            focused: Cell::new(false),
    /// +            focused: Cell::new(true),
    /// ```
    #[test]
    fn a_slot_told_no_focus_makes_an_unfocused_adapter() {
        let adapters = Adapters::new();
        let (shared, slot, _) = bridge(&adapters);
        ask(&shared);
        let end = slot.listeners_changed(&shared, NamedListeners::NONE, |focused| {
            Adapters::make_focused(&adapters, focused)
        });
        assert_eq!(end, TreeEnd::Ended);
        assert_eq!(slot.with(|adapter| adapter.focused), Some(false));
    }

    /// A new adapter starts from the focus last told, at an end and at a
    /// refill. Red-check: make it unfocused at an end (VoiceOver takes the
    /// key window's view for an unfocused one until the next key change).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    ///  failure.retire(asked);
    /// -        let focused = self.focused.get();
    /// +        let focused = false;
    /// ```
    /// Or at a refill.
    /// ```diff
    /// src/accessibility/apple/listening.rs
    ///  let mut failure = FirstPanic::new();
    /// -        let focused = self.focused.get();
    /// +        let focused = false;
    /// ```
    #[test]
    fn a_new_adapter_starts_from_the_focus_last_told() {
        for focused in [true, false] {
            let adapters = Adapters::new();
            let (shared, slot, _) = bridge(&adapters);
            slot.set_focused(focused);
            ask(&shared);
            let end = slot.listeners_changed(&shared, NamedListeners::NONE, |focused| {
                Adapters::make_focused(&adapters, focused)
            });
            assert_eq!(end, TreeEnd::Ended, "focused {focused}");
            assert_eq!(
                slot.with(|adapter| adapter.focused),
                Some(focused),
                "at the end"
            );

            let (shared, slot, _) = bridge(&adapters);
            slot.set_focused(focused);
            ask(&shared);
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot.listeners_changed(&shared, NamedListeners::NONE, |_| -> Recorded {
                    panic!("the view refused a subclass")
                })
            }));
            assert!(failed.is_err(), "focused {focused}");
            let end = slot.listeners_changed(&shared, NamedListeners::NONE, |focused| {
                Adapters::make_focused(&adapters, focused)
            });
            assert_eq!(end, TreeEnd::NotStarted, "focused {focused}");
            assert_eq!(
                slot.with(|adapter| adapter.focused),
                Some(focused),
                "at the refill"
            );
        }
    }

    /// A named technology that still runs keeps the tree and its adapter.
    #[test]
    fn a_named_technology_that_runs_keeps_the_tree() {
        let cases = [
            NamedListeners {
                voice_over: true,
                switch_control: false,
            },
            NamedListeners {
                voice_over: false,
                switch_control: true,
            },
            NamedListeners {
                voice_over: true,
                switch_control: true,
            },
        ];
        for listeners in cases {
            let adapters = Adapters::new();
            let (shared, slot, heard) = bridge(&adapters);
            ask(&shared);
            let end = slot.listeners_changed(&shared, listeners, |_| Adapters::make(&adapters));
            assert_eq!(end, TreeEnd::Listened, "{listeners:?}");
            assert!(shared.is_active(), "{listeners:?}: the tree runs");
            assert_eq!(*heard.lock(), [true], "{listeners:?}");
            assert_eq!(Adapters::log(&adapters), ["make 1"], "{listeners:?}");
        }
    }

    /// A bridge no client asked, or one its window let go of, is left as it
    /// is: no adapter is made, the root hears nothing, and a detached bridge
    /// reaches no adapter. Red-check: let `with` reach an adapter after a
    /// detach.
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        if self.detached.get() {
    /// -            return None;
    /// -        }
    /// ```
    #[test]
    fn a_tree_never_asked_for_or_let_go_of_is_left_alone() {
        let adapters = Adapters::new();
        let (shared, slot, heard) = bridge(&adapters);
        let end =
            slot.listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::NotStarted);

        ask(&shared);
        slot.detach(&shared, drop);
        let end =
            slot.listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::Detached);
        assert_eq!(*heard.lock(), [true]);
        assert_eq!(Adapters::log(&adapters), ["make 1", "drop 1"]);

        // A detach while a call through the bridge holds the adapter leaves
        // it in the slot, out of reach.
        let (shared, slot, _) = bridge(&adapters);
        let inside = slot.with(|_| slot.detach(&shared, drop));
        assert_eq!(inside, Some(()));
        assert!(
            slot.with(|_| ()).is_none(),
            "a detached bridge reaches no adapter"
        );
    }

    /// A root whose listener turned semantics on and then panicked still
    /// builds the tree, though the bridge reads inactive: the named
    /// technologies stopping tell it `false`. Red-check: end only an active
    /// bridge (the root is never told, and builds the tree for the window's
    /// life).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        } else if !shared.may_hold_a_tree() {
    /// +        } else if !shared.is_active() {
    /// ```
    #[test]
    fn a_root_whose_activation_panicked_is_told_the_tree_ended() {
        let adapters = Adapters::new();
        let slot = AdapterSlot::new(Adapters::make(&adapters));
        let shared = Arc::new(BridgeShared::new());
        let building = Arc::new(CrossThreadMutex::new(false));
        let root = Arc::clone(&building);
        shared.set_activation_listener(Arc::new(move |active| {
            *root.lock() = active;
            assert!(
                !active,
                "the root's wake failed after it turned semantics on"
            );
        }));
        ask(&shared);
        assert!(!shared.is_active() && *building.lock(), "half taken");

        let end =
            slot.listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::Ended);
        assert!(!*building.lock(), "the root stopped building");
        assert_eq!(Adapters::log(&adapters), ["make 1", "drop 1", "make 2"]);
    }

    /// The named technologies stop while a client's question runs the
    /// activation, from a nested run loop in the root's listener, or while a
    /// call through the bridge holds the adapter: the adapter stays, and the
    /// read put off from that change ends the tree once the call returned. A
    /// change that needs no end, read under the call, fills nothing. Red-check:
    /// leave out the check of the running activation (the adapter drops
    /// inside it).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        if shared.activating_here() {
    /// -            return TreeEnd::Busy(mark);
    /// -        }
    /// ```
    /// Or borrow the slot outright at the end (under a call it panics).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        let Ok(mut slot) = self.adapter.try_borrow_mut() else {
    /// -            return TreeEnd::Busy(mark);
    /// -        };
    /// +        let mut slot = self.adapter.borrow_mut();
    /// ```
    /// Or borrow it outright in the refill (the read under the call panics).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        if !self.adapter.try_borrow().is_ok_and(|slot| slot.is_none()) {
    /// +        if !self.adapter.borrow().is_none() {
    /// ```
    #[test]
    fn a_tree_is_not_ended_inside_a_call_on_its_adapter() {
        thread_local! {
            static INSIDE: RefCell<Option<TreeEnd>> = const { RefCell::new(None) };
        }
        let adapters = Adapters::new();
        let shared = Arc::new(BridgeShared::new());
        let slot = Rc::new(AdapterSlot::new(Adapters::make(&adapters)));
        UnderTest::set(&slot, &adapters);
        let weak_shared = Arc::downgrade(&shared);
        shared.set_activation_listener(Arc::new(move |active| {
            let Some(shared) = weak_shared.upgrade().filter(|_| active) else {
                return;
            };
            let end = UnderTest::with(|slot, adapters| {
                slot.listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(adapters))
            });
            INSIDE.set(end);
        }));
        ask(&shared);
        let Some(TreeEnd::Busy(mark)) = INSIDE.take() else {
            panic!("inside the activation the end is put off");
        };
        assert!(
            shared.is_active(),
            "the tree runs once the question returns"
        );

        let held = slot.with(|_| {
            slot.read_again(&shared, NamedListeners::NONE, mark, |_| {
                Adapters::make(&adapters)
            })
        });
        assert_eq!(
            held,
            Some(TreeEnd::Busy(mark)),
            "inside a call through the bridge, for the same change"
        );
        assert_eq!(Adapters::log(&adapters), ["make 1"], "the adapter stayed");

        // A change that needs no end, read under the same call, finds the
        // slot taken and fills nothing.
        let voice_over = NamedListeners {
            voice_over: true,
            switch_control: false,
        };
        let listened = slot
            .with(|_| slot.read_again(&shared, voice_over, mark, |_| Adapters::make(&adapters)));
        assert_eq!(listened, Some(TreeEnd::Listened), "a named technology runs");
        assert_eq!(
            Adapters::log(&adapters),
            ["make 1"],
            "no refill under the call"
        );

        let end = slot.read_again(&shared, NamedListeners::NONE, mark, |_| {
            Adapters::make(&adapters)
        });
        assert_eq!(end, TreeEnd::Ended, "read again after the calls");
    }

    /// A read put off from a change finds that a client asked since: the tree
    /// it started stays, and the root hears nothing. Red-check: read again
    /// with no mark (the newer client's tree ends 250 ms after it began).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        } else if ChangeMark::now(shared) != mark {
    /// +        } else if false {
    /// ```
    /// Or take the host's entry for a new change.
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            Some(again) => self.read_again(shared, listeners, again.mark, unasked),
    /// +            Some(_) => self.listeners_changed(shared, listeners, unasked),
    /// ```
    #[test]
    fn a_read_put_off_leaves_a_tree_a_client_started_since() {
        thread_local! {
            static INSIDE: RefCell<Option<TreeEnd>> = const { RefCell::new(None) };
        }
        let adapters = Adapters::new();
        let shared = Arc::new(BridgeShared::new());
        let slot = Rc::new(AdapterSlot::new(Adapters::make(&adapters)));
        UnderTest::set(&slot, &adapters);
        let heard = Heard::default();
        let log = Arc::clone(&heard);
        let weak_shared = Arc::downgrade(&shared);
        shared.set_activation_listener(Arc::new(move |active| {
            log.lock().push(active);
            let Some(shared) = weak_shared.upgrade().filter(|_| active) else {
                return;
            };
            if INSIDE.with_borrow(Option::is_some) {
                return;
            }
            let end = UnderTest::with(|slot, adapters| {
                slot.listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(adapters))
            });
            INSIDE.set(end);
        }));
        ask(&shared);
        let Some(TreeEnd::Busy(mark)) = INSIDE.with_borrow(|end| *end) else {
            panic!("inside the activation the end is put off");
        };

        // Another client asks before the read put off is due, which reaches
        // the host's entry as the busy answer asked it to.
        ask(&shared);
        let again = TreeEnd::Busy(mark).asks_again();
        let end = slot.heard(&shared, NamedListeners::NONE, again, |_| {
            Adapters::make(&adapters)
        });
        assert_eq!(end, TreeEnd::Superseded);
        assert!(shared.is_active(), "the newer client's tree runs");
        assert_eq!(*heard.lock(), [true, true], "the root heard no end");
        assert_eq!(Adapters::log(&adapters), ["make 1"], "the adapter stayed");
    }

    /// The host's entry reads a new change as the change it is: a client that
    /// asked before it keeps no tree, as one that asked after a read was put
    /// off does. Red-check: read a new change for no mark of its own.
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            None => self.listeners_changed(shared, listeners, unasked),
    /// +            None => self.read_again(shared, listeners, ChangeMark(0), unasked),
    /// ```
    /// Or answer it as a named technology running (the tree stays).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            None => self.listeners_changed(shared, listeners, unasked),
    /// +            None => TreeEnd::Listened,
    /// ```
    #[test]
    fn the_hosts_entry_ends_the_tree_for_a_new_change() {
        let adapters = Adapters::new();
        let (shared, slot, heard) = bridge(&adapters);
        ask(&shared);
        ask(&shared);
        let end = slot.heard(&shared, NamedListeners::NONE, None, |_| {
            Adapters::make(&adapters)
        });
        assert_eq!(end, TreeEnd::Ended);
        assert!(!shared.is_active(), "the tree ended");
        assert_eq!(heard.lock().last(), Some(&false), "the root was told");
    }

    /// Only a busy bridge reads who listens again, after `BUSY_RETRY` and for
    /// the change it read: the other answers stand until the next change.
    /// Red-check: never ask again (a change told inside an activation is
    /// never acted on).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            Self::Busy(mark) => Some(ReadAgain {
    /// -                after: BUSY_RETRY,
    /// -                mark,
    /// -            }),
    /// +            Self::Busy(_) => None,
    /// ```
    #[test]
    fn only_a_busy_bridge_asks_again() {
        let mark = super::ChangeMark(7);
        let cases = [
            (
                TreeEnd::Busy(mark),
                Some(super::ReadAgain {
                    after: BUSY_RETRY,
                    mark,
                }),
            ),
            (TreeEnd::Ended, None),
            (TreeEnd::Listened, None),
            (TreeEnd::NotStarted, None),
            (TreeEnd::Detached, None),
            (TreeEnd::Superseded, None),
        ];
        for (end, again) in cases {
            assert_eq!(end.asks_again(), again, "{end:?}");
        }
    }

    /// The window closes from the root's listener, inside a client's
    /// question: the adapter AppKit is inside is not dropped there but handed
    /// on to be dropped once the call returned, and a detach outside any
    /// activation drops it at once. Red-check: drop it in the detach
    /// whatever runs (the adapter's state is freed under AppKit's call).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            Some(adapter) if shared.activating_here() => inside(adapter),
    /// ```
    #[test]
    fn a_window_closed_inside_its_activation_drops_the_adapter_after_it() {
        thread_local! {
            static HANDED_ON: RefCell<Vec<Recorded>> = const { RefCell::new(Vec::new()) };
        }
        let adapters = Adapters::new();
        let shared = Arc::new(BridgeShared::new());
        let slot = Rc::new(AdapterSlot::new(Adapters::make(&adapters)));
        UnderTest::set(&slot, &adapters);
        let weak_shared = Arc::downgrade(&shared);
        shared.set_activation_listener(Arc::new(move |active| {
            let Some(shared) = weak_shared.upgrade().filter(|_| active) else {
                return;
            };
            UnderTest::with(|slot, _| {
                slot.detach(&shared, |adapter| {
                    HANDED_ON.with_borrow_mut(|on| on.push(adapter));
                });
            });
        }));
        ask(&shared);
        assert_eq!(
            Adapters::log(&adapters),
            ["make 1"],
            "not dropped inside the call"
        );
        assert_eq!(HANDED_ON.with_borrow(Vec::len), 1, "handed on");
        drop(HANDED_ON.take());
        assert_eq!(Adapters::log(&adapters), ["make 1", "drop 1"]);

        let (shared, slot, _) = bridge(&adapters);
        slot.detach(&shared, |_| {
            panic!("no activation runs: the adapter drops at once")
        });
        assert_eq!(
            Adapters::log(&adapters),
            ["make 1", "drop 1", "make 2", "drop 2"]
        );
    }

    /// The window closes while the end or the refill makes the next adapter:
    /// the adapter made is dropped, not put back. Red-check: leave out the
    /// detached check before the end's put-back (an adapter outlives the view
    /// it subclasses).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    ///  failure.retire(asked);
    ///  let focused = self.focused.get();
    ///  if let Some(adapter) = failure.contain(|| unasked(focused))
    /// -            && !self.detached.get()
    /// ```
    /// Or before the refill's.
    /// ```diff
    /// src/accessibility/apple/listening.rs
    ///  let mut failure = FirstPanic::new();
    ///  let focused = self.focused.get();
    ///  if let Some(adapter) = failure.contain(|| unasked(focused))
    /// -            && !self.detached.get()
    /// ```
    #[test]
    fn an_adapter_made_while_the_window_closes_is_dropped() {
        for refill in [false, true] {
            let adapters = Adapters::new();
            let (shared, slot, _) = bridge(&adapters);
            let slot = Rc::new(slot);
            UnderTest::set(&slot, &adapters);
            ask(&shared);
            if refill {
                let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    slot.listeners_changed(&shared, NamedListeners::NONE, |_| -> Recorded {
                        panic!("the view refused a subclass")
                    })
                }));
                assert!(failed.is_err());
            }
            let closing = |_| {
                UnderTest::with(|slot, _| slot.detach(&shared, drop));
                Adapters::make(&adapters)
            };
            let end = slot.listeners_changed(&shared, NamedListeners::NONE, closing);
            let expected = if refill {
                TreeEnd::NotStarted
            } else {
                TreeEnd::Ended
            };
            assert_eq!(end, expected, "refill {refill}");
            assert_eq!(
                Adapters::log(&adapters),
                ["make 1", "drop 1", "make 2", "drop 2"],
                "refill {refill}: the adapter made is dropped"
            );
            assert!(slot.with(|_| ()).is_none(), "refill {refill}");
        }
    }

    /// The root's listener, told the tree ended, uses the bridge: it
    /// publishes through the new adapter, or closes the window. Neither finds
    /// the adapter held. Red-check: deactivate before the new adapter is put
    /// back (the publish finds none, and the close leaves it).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        failure.contain(|| shared.deactivate());
    /// @@
    ///  failure.retire(asked);
    /// +        failure.contain(|| shared.deactivate());
    /// ```
    #[test]
    fn a_root_told_the_tree_ended_finds_the_new_adapter() {
        thread_local! {
            static REACHED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
        }
        for closes in [false, true] {
            let adapters = Adapters::new();
            let shared = Arc::new(BridgeShared::new());
            let slot = Rc::new(AdapterSlot::new(Adapters::make(&adapters)));
            UnderTest::set(&slot, &adapters);
            let weak_shared = Arc::downgrade(&shared);
            shared.set_activation_listener(Arc::new(move |active| {
                if active {
                    return;
                }
                let Some(shared) = weak_shared.upgrade() else {
                    return;
                };
                UnderTest::with(|slot, _| {
                    if let Some(number) = slot.with(|adapter| adapter.number) {
                        REACHED.with_borrow_mut(|reached| reached.push(number));
                    }
                    if closes {
                        slot.detach(&shared, drop);
                    }
                });
            }));
            ask(&shared);
            let end = slot
                .listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(&adapters));
            assert_eq!(end, TreeEnd::Ended, "closes: {closes}");
            assert_eq!(REACHED.take(), [2], "closes: {closes}");
            let expected: &[&str] = if closes {
                &["make 1", "drop 1", "make 2", "drop 2"]
            } else {
                &["make 1", "drop 1", "make 2"]
            };
            assert_eq!(Adapters::log(&adapters), expected, "closes: {closes}");
        }
    }

    thread_local! {
        /// The bridge a test's root listener reaches: the listener is
        /// `Send + Sync`, and the bridge lives on the test's thread.
        static UNDER_TEST: RefCell<Option<UnderTest>> = const { RefCell::new(None) };
    }

    /// The bridge the root's listener of this thread's test reaches, and the
    /// adapters it makes.
    struct UnderTest {
        slot: Weak<AdapterSlot<Recorded>>,
        adapters: Rc<RefCell<Adapters>>,
    }

    impl UnderTest {
        fn set(slot: &Rc<AdapterSlot<Recorded>>, adapters: &Rc<RefCell<Adapters>>) {
            UNDER_TEST.set(Some(Self {
                slot: Rc::downgrade(slot),
                adapters: Rc::clone(adapters),
            }));
        }

        /// `body` with the bridge and its adapters, while the bridge lives;
        /// no borrow of the slot is held while it runs.
        fn with<R>(
            body: impl FnOnce(&AdapterSlot<Recorded>, &Rc<RefCell<Adapters>>) -> R,
        ) -> Option<R> {
            let (slot, adapters) = UNDER_TEST.with_borrow(|under_test| {
                let under_test = under_test.as_ref()?;
                Some((under_test.slot.upgrade()?, Rc::clone(&under_test.adapters)))
            })?;
            Some(body(&slot, &adapters))
        }
    }

    /// Each failure of an end runs the rest and is resumed first-come: the
    /// asked adapter's drop, the factory and the root's listener told
    /// `false`. Whatever panics, the root hears `false`. Red-check: drop the
    /// asked adapter uncontained (the later steps do not run).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        failure.retire(asked);
    /// +        drop(asked);
    /// ```
    /// Or make the next adapter uncontained (the root is never told).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    ///  failure.retire(asked);
    ///  let focused = self.focused.get();
    /// -        if let Some(adapter) = failure.contain(|| unasked(focused))
    /// +        if let Some(adapter) = Some(unasked(focused))
    /// ```
    /// Or deactivate uncontained (a later panic hides the first).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        failure.contain(|| shared.deactivate());
    /// +        shared.deactivate();
    /// ```
    #[test]
    fn an_end_that_panics_runs_its_other_steps_and_resumes_its_first_failure() {
        struct Case {
            drop_panics: bool,
            factory_panics: bool,
            listener_panics: bool,
            resumed: &'static str,
            adapter_in_slot: bool,
        }
        let cases = [
            Case {
                drop_panics: false,
                factory_panics: true,
                listener_panics: false,
                resumed: "the view refused a subclass",
                adapter_in_slot: false,
            },
            Case {
                drop_panics: false,
                factory_panics: false,
                listener_panics: true,
                resumed: "the root failed to stop",
                adapter_in_slot: true,
            },
            Case {
                drop_panics: false,
                factory_panics: true,
                listener_panics: true,
                resumed: "the view refused a subclass",
                adapter_in_slot: false,
            },
            Case {
                drop_panics: true,
                factory_panics: false,
                listener_panics: false,
                resumed: "the subclass would not come off",
                adapter_in_slot: true,
            },
            Case {
                drop_panics: true,
                factory_panics: true,
                listener_panics: true,
                resumed: "the subclass would not come off",
                adapter_in_slot: false,
            },
        ];
        for case in cases {
            let name = format!(
                "drop {}, factory {}, listener {}",
                case.drop_panics, case.factory_panics, case.listener_panics
            );
            let adapters = Adapters::new();
            let mut first = Adapters::make(&adapters);
            first.panics_as_it_drops = case.drop_panics;
            let slot = AdapterSlot::new(first);
            let shared = Arc::new(BridgeShared::new());
            let heard = Heard::default();
            let log = Arc::clone(&heard);
            // The root fails to stop once, as a wake that panicked would.
            let fails_once = Arc::new(AtomicBool::new(case.listener_panics));
            shared.set_activation_listener(Arc::new(move |active| {
                log.lock().push(active);
                assert!(
                    active || !fails_once.swap(false, Ordering::SeqCst),
                    "the root failed to stop"
                );
            }));
            ask(&shared);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot.listeners_changed(&shared, NamedListeners::NONE, |_| {
                    assert!(!case.factory_panics, "the view refused a subclass");
                    Adapters::make(&adapters)
                })
            }));
            let payload = outcome.expect_err("a panic reaches the caller");
            assert_eq!(text(payload.as_ref()), case.resumed, "{name}");
            assert_eq!(
                *heard.lock(),
                [true, false],
                "{name}: the root heard the end"
            );
            assert_eq!(slot.with(|_| ()).is_some(), case.adapter_in_slot, "{name}");

            // The next change sets right what the panic left: a root that
            // failed to stop is told again, and an empty slot is filled.
            let next = slot
                .listeners_changed(&shared, NamedListeners::NONE, |_| Adapters::make(&adapters));
            assert!(
                matches!(next, TreeEnd::Ended | TreeEnd::NotStarted),
                "{name}: {next:?}"
            );
            let told_again: &[bool] = if case.listener_panics {
                &[true, false, false]
            } else {
                &[true, false]
            };
            assert_eq!(*heard.lock(), told_again, "{name}: what the root heard");
            assert!(!shared.is_active(), "{name}: no tree after the next change");
            assert!(
                slot.with(|_| ()).is_some(),
                "{name}: an adapter waits for the next client"
            );
        }
    }

    /// An adapter a window let go of inside its activation is handed back
    /// while the activation runs, and dropped once it returned. Red-check:
    /// drop it whatever runs (the adapter's state is freed under AppKit's
    /// call).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -    if shared.activating_here() {
    /// +    if false {
    ///          Some(adapter)
    /// ```
    /// Or never drop it (it is kept for good).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        drop(adapter);
    /// -        None
    /// +        Some(adapter)
    /// ```
    #[test]
    fn a_let_go_adapter_drops_only_outside_its_activation() {
        thread_local! {
            static INSIDE: RefCell<Option<bool>> = const { RefCell::new(None) };
        }
        let adapters = Adapters::new();
        let shared = Arc::new(BridgeShared::new());
        let slot = Rc::new(AdapterSlot::new(Adapters::make(&adapters)));
        UnderTest::set(&slot, &adapters);
        let weak_shared = Arc::downgrade(&shared);
        shared.set_activation_listener(Arc::new(move |active| {
            let Some(shared) = weak_shared.upgrade().filter(|_| active) else {
                return;
            };
            let kept = UnderTest::with(|_, adapters| {
                super::drop_unless_inside(Adapters::make(adapters), &shared).is_some()
            });
            INSIDE.set(kept);
        }));
        ask(&shared);
        assert_eq!(
            INSIDE.take(),
            Some(true),
            "handed back inside the activation"
        );

        let outside = super::drop_unless_inside(Adapters::make(&adapters), &shared);
        assert!(outside.is_none(), "dropped outside it");
        assert_eq!(
            Adapters::log(&adapters),
            ["make 1", "make 2", "drop 2", "make 3", "drop 3"]
        );
    }

    /// A call on the adapter made while another call holds it (a publish the
    /// adapter's own activation causes) is refused, not a panic. Red-check:
    /// borrow the adapter outright (the inner call panics on the borrow).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        let mut adapter = self.adapter.try_borrow_mut().ok()?;
    /// +        let mut adapter = self.adapter.borrow_mut();
    /// ```
    #[test]
    fn a_call_on_the_adapter_inside_another_is_refused() {
        let adapters = Adapters::new();
        let slot = AdapterSlot::new(Adapters::make(&adapters));
        let inner = slot.with(|_| slot.with(|adapter| adapter.number));
        assert_eq!(
            inner,
            Some(None),
            "the outer call runs and the inner is refused"
        );
    }

    /// An end whose adapter could not be made leaves the slot empty, and the
    /// next change of the listeners, whatever it says, fills it, so the next
    /// client's question finds an adapter. A refill whose adapter could not be
    /// made either resumes that panic and leaves the slot for the change after
    /// it. Red-check: leave the slot as the failed end left it (the window
    /// answers no client for its life).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -            self.refill(unasked);
    /// ```
    /// Or drop the refill's resume (its panic is lost).
    /// ```diff
    /// src/accessibility/apple/listening.rs
    /// -        failure.resume();
    ///      }
    /// ```
    #[test]
    fn a_slot_a_failed_end_emptied_takes_an_adapter_at_the_next_change() {
        let voice_over = NamedListeners {
            voice_over: true,
            switch_control: false,
        };
        for next in [voice_over, NamedListeners::NONE] {
            let adapters = Adapters::new();
            let (shared, slot, _) = bridge(&adapters);
            ask(&shared);
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot.listeners_changed(&shared, NamedListeners::NONE, |_| -> Recorded {
                    panic!("the view refused a subclass")
                })
            }));
            assert!(failed.is_err(), "{next:?}");
            assert!(
                slot.with(|_| ()).is_none(),
                "{next:?}: no adapter answers a client"
            );

            let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot.listeners_changed(&shared, next, |_| -> Recorded {
                    panic!("the view refused a subclass again")
                })
            }));
            assert!(
                refused.is_err(),
                "{next:?}: the refill resumes its factory's panic"
            );
            assert!(
                slot.with(|_| ()).is_none(),
                "{next:?}: the slot stays empty"
            );

            let end = slot.listeners_changed(&shared, next, |_| Adapters::make(&adapters));
            assert_ne!(end, TreeEnd::Ended, "{next:?}: nothing runs to end");
            assert_eq!(slot.with(|adapter| adapter.number), Some(2), "{next:?}");
        }
    }
}
