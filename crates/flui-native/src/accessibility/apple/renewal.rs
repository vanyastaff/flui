//! The end of a macOS window's tree when the assistive technologies macOS
//! names stop, and the adapter a bridge renews to end it.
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

use flui_foundation::panic::FirstPanic;

use crate::accessibility::bridge::BridgeShared;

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
pub(crate) enum Renewal {
    /// The tree ended, and an adapter no client asked waits for the next one.
    Ended,
    /// A named technology still runs: the tree stays.
    Listened,
    /// No client has the tree: there is none to end.
    NotStarted,
    /// The window let go of its bridge.
    Detached,
    /// The adapter is in use on this thread, by its activation or a call
    /// through the bridge: ask again once that returns.
    Busy,
}

/// The adapter, `A`, of one window's bridge, which a renewal replaces.
pub(crate) struct Renewable<A> {
    adapter: RefCell<Option<A>>,
    /// The window let go of the bridge: no adapter is put back or made, and
    /// every later call through a still-live `Rc` clone does nothing.
    detached: Cell<bool>,
}

impl<A> Renewable<A> {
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
    /// thread holds it, with the bridge, since no renewal makes or takes one
    /// after a detach. Idempotent.
    pub(crate) fn detach(&self) {
        self.detached.set(true);
        let adapter = self
            .adapter
            .try_borrow_mut()
            .ok()
            .and_then(|mut adapter| adapter.take());
        drop(adapter);
    }

    /// macOS says `listeners` run. With neither, the tree of `shared` ends:
    /// the asked adapter drops, `unasked` makes the one the next client asks,
    /// and only then is the bridge deactivated, so a composition root whose
    /// listener panics still leaves a bridge that answers the next client.
    ///
    /// The asked adapter drops before the next one is made, since a view
    /// takes one subclassing adapter at a time. Nothing is renewed while the
    /// adapter's activation runs on this thread: AppKit is inside the adapter
    /// then, and dropping it would free state the call still uses.
    ///
    /// # Panics
    /// Resumes the first panic of `unasked` or of the composition root's
    /// listener, once both ran: an adapter that could not be made leaves the
    /// window answering no client, and the bridge is deactivated anyway, so
    /// the root still stops building the tree.
    pub(crate) fn listeners_changed(
        &self,
        shared: &BridgeShared,
        listeners: NamedListeners,
        unasked: impl FnOnce() -> A,
    ) -> Renewal {
        if listeners.any() {
            return Renewal::Listened;
        }
        if self.detached.get() {
            return Renewal::Detached;
        }
        if !shared.is_active() {
            return Renewal::NotStarted;
        }
        if shared.activating_here() {
            return Renewal::Busy;
        }
        let Ok(mut slot) = self.adapter.try_borrow_mut() else {
            return Renewal::Busy;
        };
        let asked = slot.take();
        drop(slot);
        drop(asked);
        let mut failure = FirstPanic::new();
        if let Some(adapter) = failure.contain(unasked)
            && !self.detached.get()
        {
            *self.adapter.borrow_mut() = Some(adapter);
        }
        failure.contain(|| shared.deactivate());
        failure.resume();
        Renewal::Ended
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::{Rc, Weak};
    use std::sync::Arc;

    use accesskit::ActivationHandler as _;
    use flui_foundation::sync::CrossThreadMutex;

    use super::{NamedListeners, Renewable, Renewal};
    use crate::accessibility::bridge::{Activation, BridgeShared};

    /// What the adapters of one bridge did, in order.
    type Log = Rc<RefCell<Vec<String>>>;

    /// An adapter that records its making and its drop.
    struct Recorded {
        number: usize,
        log: Log,
    }

    impl Drop for Recorded {
        fn drop(&mut self) {
            self.log.borrow_mut().push(format!("drop {}", self.number));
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
            }
        }

        fn log(this: &Rc<RefCell<Self>>) -> Vec<String> {
            this.borrow().log.borrow().clone()
        }
    }

    /// A bridge over its first adapter, and what its composition root heard.
    fn bridge(
        adapters: &Rc<RefCell<Adapters>>,
    ) -> (
        Arc<BridgeShared>,
        Renewable<Recorded>,
        Arc<CrossThreadMutex<Vec<bool>>>,
    ) {
        let shared = Arc::new(BridgeShared::new());
        let heard = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        shared.set_activation_listener(Arc::new(move |active| log.lock().push(active)));
        (shared, Renewable::new(Adapters::make(adapters)), heard)
    }

    /// A client asks the bridge's adapter for the tree.
    fn ask(shared: &Arc<BridgeShared>) {
        drop(Activation(Arc::clone(shared)).request_initial_tree());
    }

    /// The tree a client asked for ends when neither named technology runs,
    /// and the next client starts it again. Red-check: keep the asked adapter
    /// (it answers its last tree and asks nobody), or leave out the
    /// deactivation (the root goes on building the tree).
    #[test]
    fn the_tree_ends_when_no_named_technology_runs_and_starts_again() {
        let adapters = Adapters::new();
        let (shared, renewable, heard) = bridge(&adapters);
        for round in 1..=2 {
            ask(&shared);
            assert!(shared.is_active(), "round {round}: the tree runs");
            let renewal = renewable
                .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
            assert_eq!(renewal, Renewal::Ended, "round {round}");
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
            let (shared, renewable, heard) = bridge(&adapters);
            ask(&shared);
            let renewal =
                renewable.listeners_changed(&shared, listeners, || Adapters::make(&adapters));
            assert_eq!(renewal, Renewal::Listened, "{listeners:?}");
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
        let (shared, renewable, heard) = bridge(&adapters);
        let renewal = renewable
            .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(renewal, Renewal::NotStarted);

        ask(&shared);
        renewable.detach();
        let renewal = renewable
            .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(renewal, Renewal::Detached);
        assert_eq!(*heard.lock(), [true]);
        assert_eq!(Adapters::log(&adapters), ["make 1", "drop 1"]);
    }

    /// The named technologies stop while a client's question runs the
    /// activation, from a nested run loop in the root's listener: the
    /// adapter AppKit is inside stays, and the bridge is asked again later.
    /// Red-check: leave out the activation check (the adapter drops under
    /// the call).
    #[test]
    fn a_tree_is_not_renewed_inside_its_own_activation() {
        thread_local! {
            static INSIDE: RefCell<Option<Renewal>> = const { RefCell::new(None) };
        }
        let adapters = Adapters::new();
        let shared = Arc::new(BridgeShared::new());
        let renewable = Rc::new(Renewable::new(Adapters::make(&adapters)));
        UnderTest::set(&renewable, &adapters);
        let weak_shared = Arc::downgrade(&shared);
        shared.set_activation_listener(Arc::new(move |active| {
            let Some(shared) = weak_shared.upgrade().filter(|_| active) else {
                return;
            };
            let renewal = UnderTest::with(|renewable, adapters| {
                renewable
                    .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(adapters))
            });
            INSIDE.set(renewal);
        }));
        ask(&shared);
        assert_eq!(INSIDE.take(), Some(Renewal::Busy));
        assert!(
            shared.is_active(),
            "the tree runs once the question returns"
        );
        assert_eq!(Adapters::log(&adapters), ["make 1"]);

        let renewal = renewable
            .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(renewal, Renewal::Ended, "asked again after the question");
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
            let renewable = Rc::new(Renewable::new(Adapters::make(&adapters)));
            UnderTest::set(&renewable, &adapters);
            shared.set_activation_listener(Arc::new(move |active| {
                if active {
                    return;
                }
                UnderTest::with(|renewable, _| {
                    if let Some(number) = renewable.with(|adapter| adapter.number) {
                        REACHED.with_borrow_mut(|reached| reached.push(number));
                    }
                    if closes {
                        renewable.detach();
                    }
                });
            }));
            ask(&shared);
            let renewal = renewable
                .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
            assert_eq!(renewal, Renewal::Ended, "closes: {closes}");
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
        renewable: Weak<Renewable<Recorded>>,
        adapters: Rc<RefCell<Adapters>>,
    }

    impl UnderTest {
        fn set(renewable: &Rc<Renewable<Recorded>>, adapters: &Rc<RefCell<Adapters>>) {
            UNDER_TEST.set(Some(Self {
                renewable: Rc::downgrade(renewable),
                adapters: Rc::clone(adapters),
            }));
        }

        /// `body` with the bridge and its adapters, while the bridge lives;
        /// no borrow of the slot is held while it runs.
        fn with<R>(
            body: impl FnOnce(&Renewable<Recorded>, &Rc<RefCell<Adapters>>) -> R,
        ) -> Option<R> {
            let (renewable, adapters) = UNDER_TEST.with_borrow(|under_test| {
                let under_test = under_test.as_ref()?;
                Some((
                    under_test.renewable.upgrade()?,
                    Rc::clone(&under_test.adapters),
                ))
            })?;
            Some(body(&renewable, &adapters))
        }
    }

    /// A new adapter that cannot be made leaves the window answering no
    /// client, and the tree still ends; the caller hears the factory's panic,
    /// not one of the root's. Red-check: deactivate only after the factory
    /// returns (the root goes on building the tree).
    #[test]
    fn a_renewal_whose_adapter_panics_still_ends_the_tree() {
        let adapters = Adapters::new();
        let (shared, renewable, heard) = bridge(&adapters);
        ask(&shared);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            renewable.listeners_changed(&shared, NamedListeners::NONE, || -> Recorded {
                panic!("the view refused a subclass")
            })
        }));
        let payload = outcome.expect_err("the factory's panic reaches the caller");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"the view refused a subclass")
        );
        assert!(!shared.is_active(), "the tree ended");
        assert_eq!(*heard.lock(), [true, false]);
        assert!(
            renewable.with(|_| ()).is_none(),
            "no adapter answers a client"
        );
        let renewal = renewable
            .listeners_changed(&shared, NamedListeners::NONE, || Adapters::make(&adapters));
        assert_eq!(renewal, Renewal::NotStarted, "nothing runs to end");
    }
}
