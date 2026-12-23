//! The end of a macOS window's tree when the assistive technologies macOS
//! names stop, and the adapter a bridge replaces to end it.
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
/// listens again.
pub(crate) const BUSY_RETRY: Duration = Duration::from_millis(250);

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
    /// through the bridge: ask again once that returns.
    Busy,
}

impl TreeEnd {
    /// When the bridge reads who listens again: after [`BUSY_RETRY`] for a
    /// busy one, and never for the others, whose answer stands until the
    /// next change.
    pub(crate) fn asks_again(self) -> Option<Duration> {
        match self {
            Self::Busy => Some(BUSY_RETRY),
            Self::Ended | Self::Listened | Self::NotStarted | Self::Detached => None,
        }
    }
}

/// The adapter, `A`, of one window's bridge, which the tree's end replaces.
pub(crate) struct AdapterSlot<A> {
    adapter: RefCell<Option<A>>,
    /// The window let go of the bridge: no adapter is put back or made, and
    /// every later call through a still-live `Rc` clone does nothing.
    detached: Cell<bool>,
}

impl<A> AdapterSlot<A> {
    /// The bridge's first adapter.
    pub(crate) fn new(adapter: A) -> Self {
        Self {
            adapter: RefCell::new(Some(adapter)),
            detached: Cell::new(false),
        }
    }

    /// `change` on the adapter, unless the bridge is detached or a call on
    /// this thread already holds the adapter.
    pub(crate) fn with<R>(&self, change: impl FnOnce(&mut A) -> R) -> Option<R> {
        let mut adapter = self.adapter.try_borrow_mut().ok()?;
        adapter.as_mut().map(change)
    }

    /// Let go of the adapter for good: it drops now, or, while a call on this
    /// thread holds it, with the bridge, since no change of the listeners
    /// makes or takes one after a detach. Idempotent.
    pub(crate) fn detach(&self) {
        self.detached.set(true);
        let adapter = self
            .adapter
            .try_borrow_mut()
            .ok()
            .and_then(|mut adapter| adapter.take());
        drop(adapter);
    }

    /// macOS says `listeners` run. With neither, while the root may be
    /// building a tree (`BridgeShared::may_hold_a_tree`, which counts an
    /// activation whose listener panicked), the tree of `shared` ends: the
    /// asked adapter is retired, `unasked` makes the one the next client
    /// asks, and only then is the bridge deactivated, so a composition root
    /// whose listener panics still leaves a bridge that answers the next
    /// client.
    ///
    /// The asked adapter drops before the next one is made, since a view
    /// takes one subclassing adapter at a time. Nothing is replaced while the
    /// adapter's activation runs on this thread: AppKit is inside the adapter
    /// then, and dropping it would free state the call still uses.
    ///
    /// With nothing to end, a slot an earlier end left empty (its adapter
    /// could not be made) takes one now, so the next client's question finds
    /// an adapter.
    ///
    /// # Panics
    /// Resumes the first panic of the asked adapter's drop, of `unasked` and
    /// of the composition root's listener, once all three ran: an adapter that
    /// could not be made leaves the slot empty, and the bridge is deactivated
    /// anyway, so the root still stops building the tree.
    pub(crate) fn listeners_changed(
        &self,
        shared: &BridgeShared,
        listeners: NamedListeners,
        unasked: impl FnOnce() -> A,
    ) -> TreeEnd {
        if self.detached.get() {
            return TreeEnd::Detached;
        }
        let nothing_to_end = if listeners.any() {
            Some(TreeEnd::Listened)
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
            return TreeEnd::Busy;
        }
        let Ok(mut slot) = self.adapter.try_borrow_mut() else {
            return TreeEnd::Busy;
        };
        let asked = slot.take();
        drop(slot);
        let mut failure = FirstPanic::new();
        failure.retire(asked);
        if let Some(adapter) = failure.contain(unasked)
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
    fn refill(&self, unasked: impl FnOnce() -> A) {
        if !self.adapter.try_borrow().is_ok_and(|slot| slot.is_none()) {
            return;
        }
        let mut failure = FirstPanic::new();
        if let Some(adapter) = failure.contain(unasked)
            && !self.detached.get()
            && let Ok(mut slot) = self.adapter.try_borrow_mut()
        {
            *slot = Some(adapter);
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

    use super::{AdapterSlot, BUSY_RETRY, NamedListeners, TreeEnd};
    use crate::accessibility::bridge::{Activation, BridgeShared};

    /// What the adapters of one bridge did, in order.
    type Log = Rc<RefCell<Vec<String>>>;

    /// An adapter that records its making and its drop, and panics as it
    /// drops when made to.
    struct Recorded {
        number: usize,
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
            let mut adapters = this.borrow_mut();
            adapters.made += 1;
            let number = adapters.made;
            adapters.log.borrow_mut().push(format!("make {number}"));
            Recorded {
                number,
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
    /// and the next client starts it again. Red-check: keep the asked adapter
    /// (it answers its last tree and asks nobody), or leave out the
    /// deactivation (the root goes on building the tree).
    #[test]
    fn the_tree_ends_when_no_named_technology_runs_and_starts_again() {
        let adapters = Adapters::new();
        let (shared, slot, heard) = bridge(&adapters);
        for round in 1..=2 {
            ask(&shared);
            assert!(shared.is_active(), "round {round}: the tree runs");
            let end =
                slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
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
            let end = slot.listeners_changed(&shared, listeners, || Adapters::make(&adapters));
            assert_eq!(end, TreeEnd::Listened, "{listeners:?}");
            assert!(shared.is_active(), "{listeners:?}: the tree runs");
            assert_eq!(*heard.lock(), [true], "{listeners:?}");
            assert_eq!(Adapters::log(&adapters), ["make 1"], "{listeners:?}");
        }
    }

    /// A bridge no client asked, or one its window let go of, is left as it
    /// is: no adapter is made, and the root hears nothing.
    #[test]
    fn a_tree_never_asked_for_or_let_go_of_is_left_alone() {
        let adapters = Adapters::new();
        let (shared, slot, heard) = bridge(&adapters);
        let end =
            slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::NotStarted);

        ask(&shared);
        slot.detach();
        let end =
            slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::Detached);
        assert_eq!(*heard.lock(), [true]);
        assert_eq!(Adapters::log(&adapters), ["make 1", "drop 1"]);
    }

    /// A root whose listener turned semantics on and then panicked still
    /// builds the tree, though the bridge reads inactive: the named
    /// technologies stopping tell it `false`. Red-check: end only an active
    /// bridge (the root is never told, and builds the tree for the window's
    /// life).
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
            slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::Ended);
        assert!(!*building.lock(), "the root stopped building");
        assert_eq!(Adapters::log(&adapters), ["make 1", "drop 1", "make 2"]);
    }

    /// The named technologies stop while a client's question runs the
    /// activation, from a nested run loop in the root's listener: the
    /// adapter AppKit is inside stays, and the bridge is asked again later.
    /// Red-check: leave out the activation check (the adapter drops under
    /// the call).
    #[test]
    fn a_tree_is_not_renewed_inside_its_own_activation() {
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
                slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(adapters))
            });
            INSIDE.set(end);
        }));
        ask(&shared);
        assert_eq!(INSIDE.take(), Some(TreeEnd::Busy));
        assert!(
            shared.is_active(),
            "the tree runs once the question returns"
        );
        assert_eq!(Adapters::log(&adapters), ["make 1"]);

        let end =
            slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(end, TreeEnd::Ended, "asked again after the question");
    }

    /// Only a busy bridge reads who listens again, after `BUSY_RETRY`: the
    /// other answers stand until the next change. Red-check: never ask again
    /// (a change told inside an activation is never acted on).
    #[test]
    fn only_a_busy_bridge_asks_again() {
        let cases = [
            (TreeEnd::Busy, Some(BUSY_RETRY)),
            (TreeEnd::Ended, None),
            (TreeEnd::Listened, None),
            (TreeEnd::NotStarted, None),
            (TreeEnd::Detached, None),
        ];
        for (end, again) in cases {
            assert_eq!(end.asks_again(), again, "{end:?}");
        }
    }

    /// The root's listener, told the tree ended, uses the bridge: it
    /// publishes through the new adapter, or closes the window. Neither finds
    /// the adapter held. Red-check: deactivate before the new adapter is put
    /// back (the publish finds none, and the close leaves it).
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
            shared.set_activation_listener(Arc::new(move |active| {
                if active {
                    return;
                }
                UnderTest::with(|slot, _| {
                    if let Some(number) = slot.with(|adapter| adapter.number) {
                        REACHED.with_borrow_mut(|reached| reached.push(number));
                    }
                    if closes {
                        slot.detach();
                    }
                });
            }));
            ask(&shared);
            let end =
                slot.listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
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
    /// `false`. Whatever panics, the root hears `false`. Red-check: run any
    /// one of the three uncontained (the later steps do not run, or a later
    /// panic hides the first).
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
            let listener_panics = case.listener_panics;
            shared.set_activation_listener(Arc::new(move |active| {
                log.lock().push(active);
                assert!(active || !listener_panics, "the root failed to stop");
            }));
            ask(&shared);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                slot.listeners_changed(&shared, NamedListeners::NONE, || {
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
        }
    }

    /// An end whose adapter could not be made leaves the slot empty, and the
    /// next change of the listeners, whatever it says, fills it, so the next
    /// client's question finds an adapter. Red-check: leave the slot as the
    /// failed end left it (the window answers no client for its life).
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
                slot.listeners_changed(&shared, NamedListeners::NONE, || -> Recorded {
                    panic!("the view refused a subclass")
                })
            }));
            assert!(failed.is_err(), "{next:?}");
            assert!(
                slot.with(|_| ()).is_none(),
                "{next:?}: no adapter answers a client"
            );

            let end = slot.listeners_changed(&shared, next, || Adapters::make(&adapters));
            assert_ne!(end, TreeEnd::Ended, "{next:?}: nothing runs to end");
            assert_eq!(slot.with(|adapter| adapter.number), Some(2), "{next:?}");
        }
    }
}
