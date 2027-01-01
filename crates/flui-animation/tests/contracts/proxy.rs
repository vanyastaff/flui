//! Parent queries may reenter the proxy without holding its parent lock.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationStatus, ConstantAnimation, ProxyAnimation,
};
use flui_foundation::testing::child;
use flui_foundation::{ChangeNotifier, Listenable, ListenerCallback};

#[derive(Debug, Clone, Copy)]
enum Reentry {
    Value,
    Status,
    Removal,
}

struct ReentrantParentState {
    proxy: RefCell<Option<Weak<ProxyAnimation<f64>>>>,
    reentry: Reentry,
    values: ChangeNotifier,
    value_listening: RefCell<Option<flui_foundation::Subscription>>,
    statuses: Rc<ChangeNotifier>,
}

/// A source outside the framework channels whose withdrawals run their own
/// machinery: the removal reenter hook lives in the owner's own withdraw.
struct ReentrantParent {
    state: Rc<ReentrantParentState>,
}
impl std::fmt::Debug for ReentrantParent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReentrantParent").finish_non_exhaustive()
    }
}

impl std::ops::Deref for ReentrantParent {
    type Target = ReentrantParentState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl ReentrantParent {
    fn new(reentry: Reentry) -> Self {
        Self {
            state: Rc::new(ReentrantParentState {
                proxy: RefCell::new(None),
                reentry,
                values: ChangeNotifier::new(),
                value_listening: RefCell::new(None),
                statuses: Rc::new(ChangeNotifier::new()),
            }),
        }
    }
}

impl ReentrantParentState {
    fn withdraw(&self) {
        drop(self.value_listening.borrow_mut().take());
        if matches!(self.reentry, Reentry::Removal) {
            self.reenter();
        }
    }

    fn reenter(&self) {
        let proxy = self.proxy.borrow_mut().take();
        if let Some(proxy) = proxy.and_then(|proxy| proxy.upgrade()) {
            let replacement = if matches!(self.reentry, Reentry::Removal) {
                ConstantAnimation::with_status(0.75, AnimationStatus::ReverseSettled)
            } else {
                ConstantAnimation::with_status(0.75, AnimationStatus::ForwardSettled)
            };
            proxy.set_parent(std::rc::Rc::new(replacement));
        }
    }
}

impl Listenable for ReentrantParent {
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.values.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        let listening = self.values.listen_with_recovery(relay);
        *self.value_listening.borrow_mut() = Some(listening);
        // The source's withdrawal runs its own machinery (its reenter hook);
        // the subscription names the source and runs that removal.
        flui_foundation::Subscription::for_source(&self.state, (), |state, (), _recovery| {
            state.withdraw();
        })
    }
}

impl Animation<f64> for ReentrantParent {
    fn is_animating(&self) -> bool {
        false
    }

    fn value(&self) -> f64 {
        if matches!(self.reentry, Reentry::Value) {
            self.reenter();
        }
        0.25
    }
    fn status(&self) -> AnimationStatus {
        if matches!(self.reentry, Reentry::Status) {
            self.reenter();
        }
        AnimationStatus::Forward
    }

    fn listen_status_with_recovery(
        &self,
        observer: flui_animation::StatusObserver,
    ) -> flui_foundation::Subscription {
        let id = self.statuses.add_with_recovery(Rc::new(move |_recovery| {
            let _keep = &observer;
        }));
        flui_foundation::Subscription::for_source(&self.statuses, id, |source, id, recovery| {
            source.inherit_failure(recovery);
            source.take_listener(id)
        })
    }
}
fn fixture(reentry: Reentry) -> (Rc<ProxyAnimation<f64>>, Rc<AtomicUsize>) {
    let parent = std::rc::Rc::new(ReentrantParent::new(reentry));
    let proxy = Rc::new(ProxyAnimation::new(parent.clone()));
    *parent.proxy.borrow_mut() = Some(Rc::downgrade(&proxy));
    let changes = Rc::new(AtomicUsize::new(0));
    let observed = Rc::clone(&changes);
    // The counted listener stays registered for the returned proxy's whole
    // lifetime, as the id form's abandoned registration did: the subscription
    // is forgotten on purpose (a deliberate leak; it only holds a weak to the
    // channel, whose own teardown retires the callback).
    #[expect(
        clippy::mem_forget,
        reason = "a deliberate leak: the counted listener outlives the helper the way the id form's abandoned registration did"
    )]
    std::mem::forget(proxy.listen(std::rc::Rc::new(move || {
        observed.fetch_add(1, Ordering::Relaxed);
    })));
    (proxy, changes)
}

fn next_swap_still_notifies(proxy: &ProxyAnimation<f64>, changes: &AtomicUsize) {
    let before = changes.load(Ordering::Relaxed);
    proxy.set_parent(std::rc::Rc::new(ConstantAnimation::with_status(
        0.5,
        AnimationStatus::ReverseSettled,
    )));
    assert_eq!(proxy.value(), 0.5);
    assert_eq!(proxy.status(), AnimationStatus::ReverseSettled);
    assert_eq!(changes.load(Ordering::Relaxed), before + 1);
}

fn swap_with_status_change_fires_listeners() {
    let first = AnimationController::builder(Duration::from_millis(100)).build_on(None);
    let second = AnimationController::builder(Duration::from_millis(100)).build_on(None);
    second
        .controller()
        .set_value(1.0)
        .expect("no build is running");
    let proxy = ProxyAnimation::new(Rc::new(first.controller().clone()));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&seen);
    let _subscription = proxy.listen_status(Rc::new(move |status| {
        observed.borrow_mut().push(status);
    }));
    proxy.set_parent(Rc::new(second.controller().clone()));
    assert_eq!(seen.borrow().as_slice(), &[AnimationStatus::ForwardSettled]);
}

fn parent_value_may_replace_the_proxy_parent() {
    let (proxy, changes) = fixture(Reentry::Value);
    assert_eq!(proxy.value(), 0.25, "query samples its original parent");
    assert_eq!(proxy.value(), 0.75, "next query sees the replacement");
    assert_eq!(changes.load(Ordering::Relaxed), 1);
    next_swap_still_notifies(&proxy, &changes);
}

fn parent_status_may_replace_the_proxy_parent() {
    let (proxy, changes) = fixture(Reentry::Status);
    assert_eq!(proxy.status(), AnimationStatus::Forward);
    assert_eq!(proxy.status(), AnimationStatus::ForwardSettled);
    assert_eq!(proxy.value(), 0.75);
    assert_eq!(changes.load(Ordering::Relaxed), 1);
    next_swap_still_notifies(&proxy, &changes);
}

fn old_parent_status_may_reenter_during_a_swap() {
    let (proxy, changes) = fixture(Reentry::Status);
    proxy.set_parent(std::rc::Rc::new(ConstantAnimation::with_status(
        1.0,
        AnimationStatus::ForwardSettled,
    )));
    assert_eq!(
        proxy.value(),
        1.0,
        "outer swap finishes after reentrant swap"
    );
    assert_eq!(proxy.status(), AnimationStatus::ForwardSettled);
    assert_eq!(changes.load(Ordering::Relaxed), 2);
    next_swap_still_notifies(&proxy, &changes);
}

#[test]
fn proxy_parent_queries_allow_reentrant_replacement() {
    let cases: &[(&str, fn())] = &[
        (
            "parent status change",
            swap_with_status_change_fires_listeners,
        ),
        ("parent value", parent_value_may_replace_the_proxy_parent),
        ("parent status", parent_status_may_replace_the_proxy_parent),
        (
            "parent removal",
            old_parent_removal_keeps_committed_notification_order,
        ),
        (
            "old status during swap",
            old_parent_status_may_reenter_during_a_swap,
        ),
    ];
    child::of_this_test().rows(cases);
}

fn old_parent_removal_keeps_committed_notification_order() {
    let (proxy, changes) = fixture(Reentry::Removal);
    let statuses = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = statuses.clone();
    proxy
        .listen_status(std::rc::Rc::new(move |status| {
            observed.borrow_mut().push(status);
        }))
        .forget();
    proxy.set_parent(std::rc::Rc::new(ConstantAnimation::with_status(
        1.0,
        AnimationStatus::ForwardSettled,
    )));
    assert_eq!(
        proxy.value(),
        0.75,
        "removal reentry is the last committed parent"
    );
    assert_eq!(proxy.status(), AnimationStatus::ReverseSettled);
    assert_eq!(
        changes.load(Ordering::Relaxed),
        2,
        "both committed swaps notify"
    );
    assert_eq!(
        statuses.borrow().as_slice(),
        &[
            AnimationStatus::ForwardSettled,
            AnimationStatus::ReverseSettled
        ]
    );
    next_swap_still_notifies(&proxy, &changes);
}

#[test]
fn proxy_drain_retires_cascading_status_detach_immediately() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    struct DropFlag(Rc<Cell<bool>>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let initial = Rc::new(ConstantAnimation::with_status(
        0.0,
        AnimationStatus::ReverseSettled,
    ));
    let proxy = ProxyAnimation::new(initial);

    let b_dropped = Rc::new(Cell::new(false));
    let b_guard = DropFlag(Rc::clone(&b_dropped));
    let sub_b = proxy.listen_status(Rc::new(move |_| {
        let _keep = &b_guard;
    }));

    let sub_a_slot: Rc<RefCell<Option<flui_foundation::Subscription>>> =
        Rc::new(RefCell::new(None));
    let sub_a_handle = Rc::clone(&sub_a_slot);
    let sub_b_slot = RefCell::new(Some(sub_b));
    let sub_a = proxy.listen_status(Rc::new(move |_| {
        // Detaching sub_a while `delivering == true` defers sub_a's callback
        // (which owns sub_b_slot) into `proxy.inner.retired`. When `drain`
        // retires sub_a's callback, dropping sub_b detaches sub_b while
        // `delivering` is still true, pushing sub_b into `retired` as well.
        let _ = sub_a_handle.borrow_mut().take();
        let _keep = &sub_b_slot;
    }));
    *sub_a_slot.borrow_mut() = Some(sub_a);

    proxy.set_parent(Rc::new(ConstantAnimation::with_status(
        1.0,
        AnimationStatus::ForwardSettled,
    )));

    assert!(
        b_dropped.get(),
        "cascading status detach during drain must retire before drain returns"
    );
}

#[test]
fn switch_suppresses_spurious_next_ticks_and_same_status_hop() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    let current = Rc::new(
        AnimationController::builder(Duration::from_millis(100))
            .initial_value(0.2)
            .build(),
    );
    let next = Rc::new(
        AnimationController::builder(Duration::from_millis(100))
            .initial_value(0.8)
            .build(),
    );

    let switched = Rc::new(Cell::new(0usize));
    let switch = flui_animation::AnimationSwitch::new(
        Rc::clone(&current) as Rc<dyn Animation<f64>>,
        Some(Rc::clone(&next) as Rc<dyn Animation<f64>>),
    )
    .on_switched({
        let switched = Rc::clone(&switched);
        move || switched.set(switched.get() + 1)
    });

    let value_hits = Rc::new(Cell::new(0usize));
    let status_hits = Rc::new(Cell::new(0usize));
    let _vsub = switch.listen({
        let value_hits = Rc::clone(&value_hits);
        Rc::new(move || value_hits.set(value_hits.get() + 1))
    });
    let _ssub = switch.listen_status({
        let status_hits = Rc::clone(&status_hits);
        Rc::new(move |_| status_hits.set(status_hits.get() + 1))
    });

    // `next` moves from 0.8 -> 0.5 without crossing `current` at 0.2: no value
    // notification should fire because the active animation did not change.
    next.set_value(0.5).unwrap();
    assert_eq!(value_hits.get(), 0, "uncrossed next must not notify value");
    assert_eq!(switched.get(), 0);

    // `current` moves from 0.2 -> 0.3: must notify value once.
    current.set_value(0.3).unwrap();
    assert_eq!(value_hits.get(), 1, "active current tick notifies value");
    assert_eq!(switched.get(), 0);

    // `next` crosses `current` (0.5 -> 0.2 <= 0.3): must switch, notify value,
    // and NOT emit a duplicate status notification because both are ReverseSettled.
    next.set_value(0.2).unwrap();
    assert_eq!(switched.get(), 1);
    assert_eq!(value_hits.get(), 2, "crossover notifies value");
    assert_eq!(
        status_hits.get(),
        0,
        "hopping to an animation with the same status must not fire a duplicate status event"
    );

    // After switching, ticks on the promoted `next` (now `current`) must still notify.
    next.set_value(0.1).unwrap();
    assert_eq!(value_hits.get(), 3, "promoted current continues to notify");
}

#[test]
fn switch_runs_on_switched_and_value_listeners_when_new_current_status_panics() {
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Debug)]
    struct PanickingStatusAnim {
        value: Cell<f64>,
        notifier: flui_foundation::ChangeNotifier,
        panic_on_status: Cell<bool>,
    }

    impl flui_foundation::Listenable for PanickingStatusAnim {
        fn listen(
            &self,
            listener: flui_foundation::ListenerCallback,
        ) -> flui_foundation::Subscription {
            self.notifier.listen(listener)
        }
        fn listen_with_recovery(
            &self,
            listener: flui_foundation::ListenerObserver,
        ) -> flui_foundation::Subscription {
            self.notifier.listen_with_recovery(listener)
        }
    }

    impl Animation<f64> for PanickingStatusAnim {
        fn value(&self) -> f64 {
            self.value.get()
        }
        fn status(&self) -> AnimationStatus {
            assert!(!self.panic_on_status.get(), "new_current.status boom");
            AnimationStatus::ReverseSettled
        }
        fn is_animating(&self) -> bool {
            false
        }
        fn listen_status_with_recovery(
            &self,
            _observer: flui_animation::StatusObserver,
        ) -> flui_foundation::Subscription {
            flui_foundation::Subscription::inert()
        }
    }

    let current = Rc::new(PanickingStatusAnim {
        value: Cell::new(0.2),
        notifier: flui_foundation::ChangeNotifier::new(),
        panic_on_status: Cell::new(false),
    });
    let next = Rc::new(PanickingStatusAnim {
        value: Cell::new(0.8),
        notifier: flui_foundation::ChangeNotifier::new(),
        panic_on_status: Cell::new(true),
    });

    let switched = Rc::new(Cell::new(false));
    let value_notified = Rc::new(Cell::new(false));
    let switch = flui_animation::AnimationSwitch::new(
        Rc::clone(&current) as Rc<dyn Animation<f64>>,
        Some(Rc::clone(&next) as Rc<dyn Animation<f64>>),
    )
    .on_switched({
        let switched = Rc::clone(&switched);
        move || switched.set(true)
    });
    let _vsub = switch.listen({
        let value_notified = Rc::clone(&value_notified);
        Rc::new(move || value_notified.set(true))
    });

    let result = flui_foundation::panic::catch(|| {
        next.value.set(0.1);
        next.notifier.notify_listeners();
    });
    assert!(result.is_err(), "panic from new_current.status surfaces");
    assert!(
        switched.get(),
        "on_switched must still run when new_current.status panics"
    );
    assert!(
        value_notified.get(),
        "value listeners must still run when new_current.status panics"
    );
    drop(switch);
}

#[test]
fn switch_on_switched_dropping_switch_does_not_panic_on_value_notify() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let current = Rc::new(
        AnimationController::builder(Duration::from_millis(100))
            .initial_value(0.2)
            .build(),
    );
    let next = Rc::new(
        AnimationController::builder(Duration::from_millis(100))
            .initial_value(0.8)
            .build(),
    );

    let slot: Rc<RefCell<Option<flui_animation::AnimationSwitch>>> = Rc::new(RefCell::new(None));
    let drop_slot = Rc::clone(&slot);
    let switched = Rc::new(Cell::new(false));
    let switch = flui_animation::AnimationSwitch::new(
        Rc::clone(&current) as Rc<dyn Animation<f64>>,
        Some(Rc::clone(&next) as Rc<dyn Animation<f64>>),
    )
    .on_switched({
        let switched = Rc::clone(&switched);
        move || {
            switched.set(true);
            // Dropping the last handle disposes the switch and its ChangeNotifier
            // before `setup_listeners` reaches its trailing value notification.
            drop(drop_slot.borrow_mut().take());
        }
    });
    *slot.borrow_mut() = Some(switch);

    next.set_value(0.1).unwrap();
    assert!(switched.get(), "on_switched ran and dropped the switch");
    assert!(slot.borrow().is_none());
}
