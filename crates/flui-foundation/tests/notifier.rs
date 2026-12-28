//! Notification ownership and recovery, exercised through the public API.

use flui_foundation::{
    ChangeNotifier, Listenable, Notifier, Subscription, ValueListenable, ValueNotifier,
};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Bomb {
    drops: Arc<AtomicUsize>,
    message: &'static str,
}
impl Drop for Bomb {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
        panic!("{}", self.message);
    }
}

fn non_clone_argument() {
    struct Argument(String);
    let notifier = Notifier::<Argument>::new();
    let observed = Arc::new(Mutex::new(String::new()));
    let listener_observed = Arc::clone(&observed);
    let subscription = notifier.subscribe(std::rc::Rc::new(move |argument| {
        listener_observed.lock().clone_from(&argument.0);
    }));
    let argument = Argument("borrowed value".into());
    let cloned = notifier.clone();
    cloned.notify(&argument);
    assert_eq!(*observed.lock(), argument.0);
    subscription.detach();
    observed.lock().clear();
    notifier.notify(&argument);
    assert!(observed.lock().is_empty());
}

fn borrowed_argument_type_accepts_a_non_static_reference() {
    // The reference inside Arg must remain valid until the typed notifier is
    // dropped, as it did before terminal ownership containment. The argument
    // itself is still borrowed for notification and is not a static string.
    let source = String::from("borrowed temporary argument");
    let notifier = Notifier::<&str>::new();
    let observed = Arc::new(Mutex::new(String::new()));
    let listener_observed = Arc::clone(&observed);
    // A subscription needs `Arg: 'static`; a borrowed argument registers
    // through the custody form, which lives as long as the channel.
    let _id = notifier.add_with_recovery(std::rc::Rc::new(move |argument, _recovery| {
        listener_observed.lock().clone_from(&(*argument).to_owned());
    }));
    notifier.notify(&source.as_str());
    assert_eq!(observed.lock().as_str(), "borrowed temporary argument");
    drop(notifier);
    drop(source);
}

fn non_clone_owned_value() {
    #[derive(Default, PartialEq)]
    struct OwnedValue(String);

    fn read(listenable: &impl ValueListenable<OwnedValue>) -> &str {
        &listenable.value().0
    }

    let mut notifier = ValueNotifier::new(OwnedValue("initial".into()));
    let calls = Arc::new(AtomicUsize::new(0));
    let listener_calls = Arc::clone(&calls);
    let _listening = notifier.listen(std::rc::Rc::new(move || {
        listener_calls.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(read(&notifier), "initial");
    notifier.set_value(OwnedValue("initial".into()));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    notifier.set_value(OwnedValue("changed".into()));
    let replaced = notifier.replace(OwnedValue("replacement".into()));
    assert_eq!(replaced.0, "changed");
    notifier.update(|value| value.0.push_str(" updated"));
    let taken = notifier.take();
    assert_eq!(taken.0, "replacement updated");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(read(&notifier), "");
    let extracted = notifier.into_value();
    assert_eq!(extracted.0, "");
}

fn cloneable_values_keep_independent_values_and_shared_listeners() {
    let original = ValueNotifier::new(1_u32);
    let mut cloned = original.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let listener_calls = Arc::clone(&calls);
    let _listening = original.listen(std::rc::Rc::new(move || {
        listener_calls.fetch_add(1, Ordering::SeqCst);
    }));
    cloned.set_value(2);
    assert_eq!(*original.value(), 1);
    assert_eq!(*cloned.value(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(cloned.into_value(), 2);
    assert!(
        original.is_empty(),
        "extraction disposes the shared channel"
    );
}

fn retirement_competition() {
    let notifier = Notifier::<()>::new();
    let drops = Arc::new(AtomicUsize::new(0));
    for message in ["first retirement", "second retirement"] {
        let own = std::rc::Rc::new(RefCell::new(None::<Subscription>));
        let detach_own = std::rc::Rc::clone(&own);
        let capture = Bomb {
            drops: Arc::clone(&drops),
            message,
        };
        let subscription = notifier.subscribe(std::rc::Rc::new(move |&()| {
            let _capture = &capture;
            let taken = detach_own.borrow_mut().take();
            taken.expect("installed").detach();
        }));
        *own.borrow_mut() = Some(subscription);
    }
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notifier.notify(&())))
        .expect_err("ordinary retirement propagates its first failure");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first retirement")
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "the second callback is destroyed under containment"
    );
    assert!(notifier.is_empty());
    let later = Arc::new(AtomicUsize::new(0));
    let listener_later = Arc::clone(&later);
    let _later = notifier.subscribe(std::rc::Rc::new(move |&()| {
        listener_later.fetch_add(1, Ordering::SeqCst);
    }));
    notifier.notify(&());
    assert_eq!(later.load(Ordering::SeqCst), 1);
}

/// One panicking capture, then one that only counts: a second destructor that
/// panicked while the first unwinds would abort, as in std (ADR-0281).
/// The subscriptions hold the registrations; the channel retires them first
/// when it is dropped, cleared or disposed, and the subscriptions then detach
/// quietly.
fn install_retirement_captures(
    notifier: &Notifier<()>,
    drops: &Arc<AtomicUsize>,
) -> [Subscription; 2] {
    let capture = Bomb {
        drops: Arc::clone(drops),
        message: "first terminal retirement",
    };
    let first = notifier.subscribe(std::rc::Rc::new(move |&()| {
        let _capture = &capture;
    }));
    let capture = Counted(Arc::clone(drops));
    let second = notifier.subscribe(std::rc::Rc::new(move |&()| {
        let _capture = &capture;
    }));
    [first, second]
}

fn assert_first_terminal_failure(failure: Box<dyn std::any::Any + Send>, drops: &AtomicUsize) {
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first terminal retirement")
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        2,
        "the later callback is still destroyed"
    );
    flui_foundation::panic::discard_payload(failure);
}

fn terminal_retirement_competition() {
    let notifier = Notifier::<()>::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let _held = install_retirement_captures(&notifier, &drops);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(notifier)))
        .expect_err("final physical owner propagates first retirement failure");
    assert_first_terminal_failure(failure, &drops);

    let notifier = ChangeNotifier::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let capture = Bomb {
        drops: Arc::clone(&drops),
        message: "first terminal retirement",
    };
    let _listening = notifier.listen(std::rc::Rc::new(move || {
        let _capture = &capture;
    }));
    let capture = Counted(Arc::clone(&drops));
    let _listening = notifier.listen(std::rc::Rc::new(move || {
        let _capture = &capture;
    }));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(notifier)))
        .expect_err("ChangeNotifier delegates final ownership retirement");
    assert_first_terminal_failure(failure, &drops);

    for dispose in [false, true] {
        let notifier = Notifier::<()>::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let _held = install_retirement_captures(&notifier, &drops);
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if dispose {
                notifier.dispose();
            } else {
                notifier.remove_all();
            }
        }))
        .expect_err("explicit clearing propagates first retirement failure");
        assert_first_terminal_failure(failure, &drops);
        assert!(notifier.is_empty(), "ownership committed before retirement");
        assert_eq!(notifier.is_disposed(), dispose);
        if dispose {
            notifier.dispose();
        } else {
            let calls = Arc::new(AtomicUsize::new(0));
            let observed = Arc::clone(&calls);
            let _next = notifier.subscribe(std::rc::Rc::new(move |&()| {
                observed.fetch_add(1, Ordering::SeqCst);
            }));
            notifier.notify(&());
            assert_eq!(calls.load(Ordering::SeqCst), 1, "next round progresses");
        }
    }
}

fn terminal_retirement_during_unwind_destroys_captures() {
    enum Cleanup {
        FinalOwner,
        Clear,
        Dispose,
        Detach(Option<Subscription>),
    }
    /// Fields drop in order after `drop` runs: the channel first, so its
    /// registrations retire during the unwind, then the subscriptions, which
    /// detach from a gone channel quietly.
    struct Owner {
        notifier: Notifier<()>,
        cleanup: Cleanup,
        _held: Vec<Subscription>,
    }
    impl Drop for Owner {
        fn drop(&mut self) {
            match &mut self.cleanup {
                Cleanup::FinalOwner => {}
                Cleanup::Clear => self.notifier.remove_all(),
                Cleanup::Dispose => self.notifier.dispose(),
                Cleanup::Detach(subscription) => {
                    if let Some(subscription) = subscription.take() {
                        subscription.detach();
                    }
                }
            }
        }
    }
    for operation in 0..4 {
        let notifier = Notifier::<()>::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let mut held: Vec<Subscription> = (0..2)
            .map(|_| {
                let capture = Counted(Arc::clone(&drops));
                notifier.subscribe(std::rc::Rc::new(move |&()| {
                    let _capture = &capture;
                }))
            })
            .collect();
        let cleanup = match operation {
            0 => Cleanup::FinalOwner,
            1 => Cleanup::Clear,
            2 => Cleanup::Dispose,
            _ => Cleanup::Detach(Some(held.remove(0))),
        };
        let owner = Owner {
            notifier,
            cleanup,
            _held: held,
        };
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _owner = owner;
            panic!("incoming failure");
        }))
        .expect_err("original unwind escapes unchanged");
        assert_eq!(
            flui_foundation::panic::payload_text(&*failure),
            Some("incoming failure")
        );
        assert_eq!(
            drops.load(Ordering::SeqCst),
            2,
            "captures are destroyed during the incoming unwind"
        );
        flui_foundation::panic::discard_payload(failure);
    }
}

fn healthy_terminal_retirement_waits_for_the_last_owner() {
    struct Capture {
        order: Arc<Mutex<Vec<usize>>>,
        index: usize,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            self.order.lock().push(self.index);
        }
    }
    let notifier = Notifier::<()>::new();
    let order = Arc::new(Mutex::new(Vec::new()));
    let _held: Vec<Subscription> = (0..3)
        .map(|index| {
            let capture = Capture {
                order: Arc::clone(&order),
                index,
            };
            notifier.subscribe(std::rc::Rc::new(move |&()| {
                let _capture = &capture;
            }))
        })
        .collect();
    let last_owner = notifier.clone();
    drop(notifier);
    assert!(order.lock().is_empty());
    drop(last_owner);
    assert_eq!(*order.lock(), [0, 1, 2]);
}

/// Counts its destruction, and panics with `fails` when it is set. Only one
/// destructor of a test panics: a second one panicking during that unwind
/// would abort, as in std (ADR-0281).
struct Fuse {
    drops: Arc<AtomicUsize>,
    fails: Option<&'static str>,
}
impl Drop for Fuse {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
        if let Some(message) = self.fails {
            panic!("{message}");
        }
    }
}

fn value_terminal_retirement_preserves_the_first_failure() {
    for extract in [false, true] {
        let value_drops = Arc::new(AtomicUsize::new(0));
        let listener_drops = Arc::new(AtomicUsize::new(0));
        let notifier = ValueNotifier::new(Fuse {
            drops: Arc::clone(&value_drops),
            fails: (!extract).then_some("value retirement failure"),
        });
        let capture = Fuse {
            drops: Arc::clone(&listener_drops),
            fails: extract.then_some("listener retirement failure"),
        };
        let _listening = notifier.listen(std::rc::Rc::new(move || {
            let _capture = &capture;
        }));
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            if extract {
                let _value = notifier.into_value();
            } else {
                drop(notifier);
            }
        }))
        .expect_err("the first independent owner fails");
        assert_eq!(
            flui_foundation::panic::payload_text(&*failure),
            Some(if extract {
                "listener retirement failure"
            } else {
                "value retirement failure"
            })
        );
        assert_eq!(
            value_drops.load(Ordering::SeqCst),
            1,
            "the value is destroyed"
        );
        assert_eq!(
            listener_drops.load(Ordering::SeqCst),
            1,
            "the listener capture is destroyed"
        );
        flui_foundation::panic::discard_payload(failure);
    }
}

fn value_retirement_failure_releases_the_shared_channel() {
    #[derive(Clone)]
    struct Value {
        fail: bool,
    }
    impl Drop for Value {
        fn drop(&mut self) {
            assert!(!self.fail, "value retirement failure");
        }
    }
    let mut notifier = ValueNotifier::new(Value { fail: false });
    let alias = notifier.clone();
    *notifier.value_mut() = Value { fail: true };
    let calls = Arc::new(AtomicUsize::new(0));
    let listener_drops = Arc::new(AtomicUsize::new(0));
    let capture = Counted(Arc::clone(&listener_drops));
    let observed = Arc::clone(&calls);
    let _listening = notifier.listen(std::rc::Rc::new(move || {
        let _capture = &capture;
        observed.fetch_add(1, Ordering::SeqCst);
    }));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(notifier)))
        .expect_err("the value's destructor failure propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("value retirement failure")
    );
    flui_foundation::panic::discard_payload(failure);
    alias.notify();
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the clone still notifies");
    assert_eq!(listener_drops.load(Ordering::SeqCst), 0);
    drop(alias);
    assert_eq!(
        listener_drops.load(Ordering::SeqCst),
        1,
        "the surviving clone is the last channel owner"
    );
}

struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn value_terminal_retirement_during_unwind_destroys_both() {
    let value_drops = Arc::new(AtomicUsize::new(0));
    let listener_drops = Arc::new(AtomicUsize::new(0));
    let notifier = ValueNotifier::new(Counted(Arc::clone(&value_drops)));
    let capture = Counted(Arc::clone(&listener_drops));
    let _listening = notifier.listen(std::rc::Rc::new(move || {
        let _capture = &capture;
    }));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _notifier = notifier;
        panic!("incoming value-owner failure");
    }))
    .expect_err("incoming failure escapes unchanged");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("incoming value-owner failure")
    );
    assert_eq!(value_drops.load(Ordering::SeqCst), 1);
    assert_eq!(listener_drops.load(Ordering::SeqCst), 1);
    flui_foundation::panic::discard_payload(failure);
}

fn healthy_value_extraction_preserves_reentry_and_shared_channel_disposal() {
    #[derive(Clone)]
    struct Value {
        drops: Arc<AtomicUsize>,
    }
    impl Drop for Value {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }
    struct ReentrantCapture {
        observer: ValueNotifier<Value>,
        listening: Rc<RefCell<Option<Subscription>>>,
        calls: Arc<AtomicUsize>,
    }
    impl Drop for ReentrantCapture {
        fn drop(&mut self) {
            assert!(
                self.observer.is_empty(),
                "channel emptied before captures retire"
            );
            drop(self.listening.borrow_mut().take());
            self.calls.fetch_add(1, Ordering::SeqCst);
        }
    }
    let value_drops = Arc::new(AtomicUsize::new(0));
    let reentries = Arc::new(AtomicUsize::new(0));
    let notifier = ValueNotifier::new(Value {
        drops: Arc::clone(&value_drops),
    });
    let alias = notifier.clone();
    let listening = Rc::new(RefCell::new(None));
    let capture = ReentrantCapture {
        observer: alias.clone(),
        listening: Rc::clone(&listening),
        calls: Arc::clone(&reentries),
    };
    let installed = notifier.listen(std::rc::Rc::new(move || {
        let _capture = &capture;
    }));
    *listening.borrow_mut() = Some(installed);
    let extracted = notifier.into_value();
    assert_eq!(reentries.load(Ordering::SeqCst), 1);
    assert_eq!(
        value_drops.load(Ordering::SeqCst),
        1,
        "capture's independent clone retired"
    );
    assert!(alias.is_empty(), "extraction disposes the shared channel");
    assert!(Arc::ptr_eq(&alias.value().drops, &extracted.drops));
    drop(alias);
    assert_eq!(value_drops.load(Ordering::SeqCst), 2);
    drop(extracted);
    assert_eq!(
        value_drops.load(Ordering::SeqCst),
        3,
        "returned value retires under caller ownership"
    );

    let normal = ValueNotifier::new(Value {
        drops: Arc::clone(&value_drops),
    });
    drop(normal);
    assert_eq!(
        value_drops.load(Ordering::SeqCst),
        4,
        "healthy final owner still destroys T"
    );
}

fn failure_propagates_after_healthy_tail() {
    let notifier = Notifier::<()>::new();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let first = notifier.subscribe(std::rc::Rc::new(|()| panic!("first listener failure")));
    let observed = calls.clone();
    let _counting =
        notifier.subscribe(std::rc::Rc::new(move |()| observed.set(observed.get() + 1)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notifier.notify(&())))
        .expect_err("notification propagates its first failure after the healthy tail");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first listener failure")
    );
    assert_eq!(calls.get(), 1);
    first.detach();
    notifier.notify(&());
    assert_eq!(calls.get(), 2, "the next round makes progress");
}

/// A `Listenable` that forwards the owned pair to its channel still gives its
/// listeners the channel's containment: the first failure propagates after the
/// healthy tail, and the next round makes progress.
fn adapted_listener_propagates_after_healthy_tail() {
    struct Forwarder(ChangeNotifier);
    impl Listenable for Forwarder {
        fn listen(
            &self,
            listener: flui_foundation::ListenerCallback,
        ) -> flui_foundation::Subscription {
            self.0.listen(listener)
        }
        fn listen_with_recovery(
            &self,
            relay: flui_foundation::ListenerObserver,
        ) -> flui_foundation::Subscription {
            self.0.listen_with_recovery(relay)
        }
    }
    let forwarder = Forwarder(ChangeNotifier::new());
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let first = forwarder.listen(std::rc::Rc::new(|| panic!("first listener failure")));
    let observed = calls.clone();
    let _listening = forwarder.listen(std::rc::Rc::new(move || observed.set(observed.get() + 1)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        forwarder.0.notify_listeners();
    }))
    .expect_err("notification propagates its first failure after the healthy tail");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first listener failure")
    );
    assert_eq!(calls.get(), 1);
    first.detach();
    forwarder.0.notify_listeners();
    assert_eq!(calls.get(), 2, "the next round makes progress");
}

fn disposal_silences_the_snapshot_tail() {
    let notifier = ChangeNotifier::new();
    let alias = notifier.clone();
    let _listening = notifier.listen(std::rc::Rc::new(move || alias.dispose()));
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = calls.clone();
    let _listening = notifier.listen(std::rc::Rc::new(move || observed.set(observed.get() + 1)));
    notifier.notify_listeners();
    assert_eq!(
        calls.get(),
        0,
        "disposed subscriptions do not fire from an older snapshot"
    );
}

fn caught_failure_preserves_reentrant_retirement() {
    let notifier = Notifier::<()>::new();
    let first = notifier.subscribe(std::rc::Rc::new(|()| panic!("first listener failure")));
    let alias = notifier.clone();
    let drops = Arc::new(AtomicUsize::new(0));
    let callback_drops = drops.clone();
    let late = notifier.subscribe(std::rc::Rc::new(move |()| {
        let probe = Bomb {
            drops: callback_drops.clone(),
            message: "late capture failure",
        };
        let probing = alias.subscribe(std::rc::Rc::new(move |()| {
            let _ = &probe;
        }));
        probing.detach();
    }));
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = calls.clone();
    let _counting =
        notifier.subscribe(std::rc::Rc::new(move |()| observed.set(observed.get() + 1)));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| notifier.notify(&())))
        .expect_err("first failure propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first listener failure")
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        1,
        "the late capture is destroyed under containment after a caught failure"
    );
    assert_eq!(calls.get(), 1);
    first.detach();
    late.detach();
    notifier.notify(&());
    assert_eq!(calls.get(), 2);
}

fn recursive_relay_retirement_preserves_failure() {
    use flui_foundation::panic::PanicRecovery;
    use std::cell::Cell;
    use std::rc::Rc;

    let parent = Rc::new(ChangeNotifier::new());
    let child = ChangeNotifier::new();
    let armed = Rc::new(Cell::new(false));
    let fail = Rc::clone(&armed);
    let _listening = child.listen(Rc::new(move || {
        assert!(!fail.get(), "first recursive relay failure");
    }));
    let _relaying = parent.listen_with_recovery(Rc::new(move |recovery| {
        child.notify_listeners_with_recovery(recovery);
    }));
    let nested = Cell::new(false);
    let owner = Rc::downgrade(&parent);
    let drops = Arc::new(AtomicUsize::new(0));
    let captures = Arc::clone(&drops);
    let _listening = parent.listen(Rc::new(move || {
        let owner = owner.upgrade().expect("parent remains alive");
        if !nested.replace(true) {
            owner.notify_listeners();
            nested.set(false);
        }
        let capture = Counted(Arc::clone(&captures));
        let listening = owner.listen(Rc::new(move || {
            let _capture = &capture;
        }));
        let mut recovery = PanicRecovery::new();
        owner.inherit_failure(&mut recovery.scope());
        recovery.run(|| listening.detach());
        recovery.finish();
    }));
    parent.notify_listeners();
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    armed.set(true);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        parent.notify_listeners();
    }))
    .expect_err("relay failure remains authoritative");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first recursive relay failure")
    );
    assert_eq!(
        drops.load(Ordering::SeqCst),
        4,
        "nested completion destroys its captures without clearing the outer failure"
    );
    armed.set(false);
    parent.notify_listeners();
    assert_eq!(
        drops.load(Ordering::SeqCst),
        6,
        "next healthy delivery destroys its captures too"
    );
}

#[test]
fn notifier_ownership_and_recovery() {
    const CHILD: &str = "FLUI_NOTIFIER_RECOVERY_CASE";
    if let Ok(case) = std::env::var(CHILD) {
        match case.as_str() {
            "recursive_relay_retirement_preserves_failure" => {
                recursive_relay_retirement_preserves_failure();
            }
            "failure_propagates_after_healthy_tail" => failure_propagates_after_healthy_tail(),
            "adapted_listener_propagates_after_healthy_tail" => {
                adapted_listener_propagates_after_healthy_tail();
            }
            "disposal_silences_the_snapshot_tail" => disposal_silences_the_snapshot_tail(),
            "caught_failure_preserves_reentrant_retirement" => {
                caught_failure_preserves_reentrant_retirement();
            }
            "non_clone_argument" => non_clone_argument(),
            "borrowed_argument_type_accepts_a_non_static_reference" => {
                borrowed_argument_type_accepts_a_non_static_reference();
            }
            "non_clone_owned_value" => non_clone_owned_value(),
            "cloneable_values_keep_independent_values_and_shared_listeners" => {
                cloneable_values_keep_independent_values_and_shared_listeners();
            }
            "retirement_competition" => retirement_competition(),
            "terminal_retirement_competition" => terminal_retirement_competition(),
            "terminal_retirement_during_unwind_destroys_captures" => {
                terminal_retirement_during_unwind_destroys_captures();
            }
            "healthy_terminal_retirement_waits_for_the_last_owner" => {
                healthy_terminal_retirement_waits_for_the_last_owner();
            }
            "value_terminal_retirement_preserves_the_first_failure" => {
                value_terminal_retirement_preserves_the_first_failure();
            }
            "value_retirement_failure_releases_the_shared_channel" => {
                value_retirement_failure_releases_the_shared_channel();
            }
            "value_terminal_retirement_during_unwind_destroys_both" => {
                value_terminal_retirement_during_unwind_destroys_both();
            }
            "healthy_value_extraction_preserves_reentry_and_shared_channel_disposal" => {
                healthy_value_extraction_preserves_reentry_and_shared_channel_disposal();
            }
            _ => panic!("unknown child case"),
        }
        return;
    }
    let mut failures = Vec::new();
    for case in [
        "recursive_relay_retirement_preserves_failure",
        "failure_propagates_after_healthy_tail",
        "adapted_listener_propagates_after_healthy_tail",
        "disposal_silences_the_snapshot_tail",
        "caught_failure_preserves_reentrant_retirement",
        "non_clone_argument",
        "borrowed_argument_type_accepts_a_non_static_reference",
        "non_clone_owned_value",
        "cloneable_values_keep_independent_values_and_shared_listeners",
        "retirement_competition",
        "terminal_retirement_competition",
        "terminal_retirement_during_unwind_destroys_captures",
        "healthy_terminal_retirement_waits_for_the_last_owner",
        "value_terminal_retirement_preserves_the_first_failure",
        "value_retirement_failure_releases_the_shared_channel",
        "value_terminal_retirement_during_unwind_destroys_both",
        "healthy_value_extraction_preserves_reentry_and_shared_channel_disposal",
    ] {
        let mut child =
            std::process::Command::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    "notifier::notifier_ownership_and_recovery",
                    "--nocapture",
                ])
                .env(CHILD, case)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("start isolated ownership case");
        // Drain both pipes while the child runs: panic backtraces must not fill
        // a pipe and turn the parent's timeout wait into a writer deadlock.
        let mut child_stdout = child.stdout.take().expect("piped child stdout");
        let stdout_reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            child_stdout
                .read_to_end(&mut bytes)
                .expect("read child stdout");
            bytes
        });
        let mut child_stderr = child.stderr.take().expect("piped child stderr");
        let stderr_reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            child_stderr
                .read_to_end(&mut bytes)
                .expect("read child stderr");
            bytes
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut timed_out = false;
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll ownership child") {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                timed_out = true;
                // The child may have exited between the poll and kill. Reap
                // either outcome before joining readers or advancing the table.
                let _ = child.kill();
                break child.wait().expect("reap timed-out ownership child");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let stdout_bytes = stdout_reader.join().expect("join child stdout reader");
        let stderr_bytes = stderr_reader.join().expect("join child stderr reader");
        let stdout = String::from_utf8_lossy(&stdout_bytes);
        if timed_out || !status.success() || !stdout.contains("1 passed; 0 failed") {
            failures.push(format!(
                "{case}: {status}, timed_out={timed_out}\n{stdout}\n{}",
                String::from_utf8_lossy(&stderr_bytes)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The subscription's channel binding: an id's value alone cannot name
/// another channel's registration, so a same-valued id across two channels
/// survives every detach that is not its own.
#[test]
fn a_subscription_detaches_only_its_own_channel() {
    let first = ChangeNotifier::new();
    let second = ChangeNotifier::new();

    let hits = Rc::new(AtomicUsize::new(0));
    let other = second.listen(Rc::new({
        let hits = Rc::clone(&hits);
        move || {
            hits.fetch_add(10, Ordering::SeqCst);
        }
    }));
    // Both ids are 1 (each channel mints from its own counter, from one):
    // under an id-only detach the subscription's drop would remove the
    // other channel's listener too.
    let subscribed = first.listen(Rc::new(|| ()));
    assert!(first.has_listeners() && second.has_listeners());

    drop(subscribed);
    second.notify_listeners();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        10,
        "the same-valued id on the other channel still fires"
    );

    first.notify_listeners();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        10,
        "the detached listener no longer fires"
    );

    drop(other);
    second.notify_listeners();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        10,
        "the detached listener no longer fires"
    );
}

/// A subscription to an argument-taking channel hands each round's value to
/// its listener while it is held, and detaches when it drops.
#[test]
fn a_value_subscription_reads_each_round_until_it_drops() {
    let notifier = Notifier::<u32>::new();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let subscription = notifier.subscribe(Rc::new({
        let seen = Rc::clone(&seen);
        move |value: &u32| seen.borrow_mut().push(*value)
    }));
    notifier.notify(&1);
    notifier.notify(&2);
    drop(subscription);
    notifier.notify(&3);
    assert_eq!(
        *seen.borrow(),
        vec![1, 2],
        "the dropped subscription hears nothing"
    );
    assert!(notifier.is_empty(), "the drop removed the registration");
}

/// The subscription detaches idempotently: an explicit `detach` and the drop
/// that follows remove one registration, once.
#[test]
fn a_subscription_detaches_once_and_a_second_detach_is_a_noop() {
    let notifier = ChangeNotifier::new();
    let hits = Rc::new(AtomicUsize::new(0));
    let subscription = notifier.listen(Rc::new({
        let hits = Rc::clone(&hits);
        move || {
            hits.fetch_add(1, Ordering::SeqCst);
        }
    }));
    subscription.detach();
    assert!(!notifier.has_listeners(), "the detach removed the listener");
    notifier.notify_listeners();
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

/// A channel that is disposed, or already gone, detaches quietly: the
/// subscription's drop does nothing its channel could refuse.
#[test]
fn a_subscription_on_a_disposed_or_gone_channel_detaches_quietly() {
    let disposed = ChangeNotifier::new();
    let subscription = disposed.listen(Rc::new(|| ()));
    disposed.dispose();
    drop(subscription);

    // A channel nothing else holds: its drop retires the registered listener
    // itself, and the subscription's later drop detaches nothing.
    let gone = ChangeNotifier::new();
    let subscription = gone.listen(Rc::new(|| ()));
    drop(gone);
    drop(subscription);
}

/// A subscription detached INSIDE its channel's notify round retires through
/// the round: the callback is skipped for the rest of the round and destroyed
/// after the channel's borrow is released.
#[test]
fn a_subscription_detached_inside_a_round_is_skipped_and_retired_at_its_tail() {
    let notifier = ChangeNotifier::new();

    // The detacher registers first: its callback runs before the other
    // listener's turn, drops the other listener's subscription mid-round, and
    // the round skips the removed listener.
    let subscription_held = Rc::new(std::cell::RefCell::new(None::<Subscription>));
    let detacher = notifier.listen(Rc::new({
        let subscription_held = Rc::clone(&subscription_held);
        move || *subscription_held.borrow_mut() = None
    }));
    let hits = Rc::new(AtomicUsize::new(0));
    *subscription_held.borrow_mut() = Some(notifier.listen(Rc::new({
        let hits = Rc::clone(&hits);
        move || {
            hits.fetch_add(1, Ordering::SeqCst);
        }
    })));

    // The round's snapshot carries both listeners: the detached one is
    // skipped when the round reaches it, and its callback retires at the
    // round's tail, outside the channel's borrow.
    notifier.notify_listeners();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the detached listener fired in no round"
    );
    assert!(
        subscription_held.borrow().is_none(),
        "the subscription dropped inside its round"
    );
    // The detacher is still registered: only the dropped subscription's own
    // listener is gone.
    assert!(notifier.has_listeners());
    drop(detacher);
    assert!(!notifier.has_listeners());
}

/// An inert subscription detaches nothing: the channel it was made without
/// never held a listener of its, and a separately registered one keeps
/// firing.
#[test]
fn an_inert_subscription_detaches_nothing() {
    let notifier = ChangeNotifier::new();
    let hits = Rc::new(AtomicUsize::new(0));
    let listener = notifier.listen(Rc::new({
        let hits = Rc::clone(&hits);
        move || {
            hits.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let inert = Subscription::inert();
    drop(inert);

    notifier.notify_listeners();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a separately registered listener still fires"
    );

    drop(listener);
    notifier.notify_listeners();
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "its own detach is the real one"
    );
}

/// Sets its flag when the listener's captures are destroyed.
struct CaptureLife(Rc<std::cell::Cell<bool>>);
impl Drop for CaptureLife {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

/// A listener that ends its own registration inside its call keeps its
/// captures until its round's tail: by its subscription's detach, and by a
/// withdrawal whose by-value callback the caller drops at once. Either way it
/// fires in no later round.
#[test]
fn a_listener_that_removes_itself_keeps_its_captures_until_the_tail() {
    for withdraw in [false, true] {
        let notifier = ChangeNotifier::new();
        let destroyed = Rc::new(std::cell::Cell::new(false));
        let alive_after_removal = Rc::new(std::cell::Cell::new(false));
        let calls = Rc::new(AtomicUsize::new(0));
        let own = Rc::new(RefCell::new(None::<Subscription>));
        let own_id = Rc::new(std::cell::Cell::new(None::<flui_foundation::ListenerId>));
        let listener: Rc<dyn Fn()> = Rc::new({
            let capture = CaptureLife(Rc::clone(&destroyed));
            let alive_after_removal = Rc::clone(&alive_after_removal);
            let calls = Rc::clone(&calls);
            let own = Rc::clone(&own);
            let own_id = Rc::clone(&own_id);
            let notifier = notifier.clone();
            move || {
                calls.fetch_add(1, Ordering::SeqCst);
                let subscription = own.borrow_mut().take();
                drop(subscription);
                if let Some(id) = own_id.take() {
                    drop(notifier.take_listener(id));
                }
                alive_after_removal.set(!capture.0.get());
            }
        });
        if withdraw {
            let relay = Rc::clone(&listener);
            own_id.set(Some(notifier.add_with_recovery(Rc::new(move |_| relay()))));
        } else {
            *own.borrow_mut() = Some(notifier.listen(Rc::clone(&listener)));
        }
        drop(listener);

        notifier.notify_listeners();
        assert!(
            alive_after_removal.get(),
            "the captures outlive the removal inside their own call (withdraw: {withdraw})"
        );
        assert!(
            destroyed.get(),
            "the round's tail retires the removed listener (withdraw: {withdraw})"
        );
        assert!(!notifier.has_listeners());
        notifier.notify_listeners();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "a listener that removed itself fires in no later round (withdraw: {withdraw})"
        );
    }
}

/// A listener added during a round fires from the next round on, not in the
/// round that added it.
#[test]
fn a_listener_added_during_a_round_fires_from_the_next_round() {
    let notifier = ChangeNotifier::new();
    let late_calls = Rc::new(AtomicUsize::new(0));
    let added = Rc::new(RefCell::new(Vec::<Subscription>::new()));
    let _adder = notifier.listen(Rc::new({
        let notifier = notifier.clone();
        let late_calls = Rc::clone(&late_calls);
        let added = Rc::clone(&added);
        move || {
            if added.borrow().is_empty() {
                let late_calls = Rc::clone(&late_calls);
                let subscription = notifier.listen(Rc::new(move || {
                    late_calls.fetch_add(1, Ordering::SeqCst);
                }));
                added.borrow_mut().push(subscription);
            }
        }
    }));

    notifier.notify_listeners();
    assert_eq!(
        late_calls.load(Ordering::SeqCst),
        0,
        "the round that added the listener does not reach it"
    );
    notifier.notify_listeners();
    assert_eq!(late_calls.load(Ordering::SeqCst), 1, "the next round does");
    added.borrow_mut().clear();
}

/// A channel nobody listened to has no storage and counts no listener; disposed then, it hands
/// the disposal to every clone made after; one disposed after a clone shares it as before.
#[test]
fn a_disposal_before_any_listener_reaches_every_clone() {
    let unheard = Notifier::<()>::new();
    assert_eq!(
        unheard.len(),
        0,
        "a channel without storage counts no listener"
    );
    assert!(unheard.is_empty(), "and is empty");
    unheard.dispose();
    let alias = unheard.clone();
    assert!(alias.is_disposed(), "a clone made after the disposal");
    assert!(unheard.is_disposed(), "the channel itself");

    let shared = Notifier::<()>::new();
    let alias = shared.clone();
    shared.dispose();
    assert!(alias.is_disposed(), "a clone made before the disposal");
}

/// A round with an observer on a channel nobody listens to yet runs the observer inside the
/// round's custody, as on any channel: a listener the observer adds waits for the next
/// round, and the observer's panic is the round's failure, not an unwind out of the channel.
#[test]
fn an_observer_of_a_channel_without_listeners_runs_in_the_rounds_custody() {
    use flui_foundation::panic::PanicRecovery;
    use std::cell::Cell;

    let channel = ChangeNotifier::new();
    let heard = Rc::new(Cell::new(0_u32));
    let mut held = None;
    let mut recovery = PanicRecovery::new();
    channel.notify_listeners_with_recovery_before(&mut recovery.scope(), || {
        let heard = Rc::clone(&heard);
        held = Some(channel.listen(Rc::new(move || heard.set(heard.get() + 1))));
    });
    assert!(
        recovery.into_failure().is_none(),
        "the observer ran cleanly"
    );
    assert!(held.is_some(), "the observer ran");
    assert_eq!(
        heard.get(),
        0,
        "a listener the observer adds waits for the next round"
    );
    channel.notify_listeners();
    assert_eq!(heard.get(), 1, "the next round delivers it");

    let quiet = ChangeNotifier::new();
    let mut recovery = PanicRecovery::new();
    quiet.notify_listeners_with_recovery_before(&mut recovery.scope(), || panic!("observer"));
    let failure = recovery
        .into_failure()
        .expect("the observer's panic is the round's failure");
    assert_eq!(failure.payload().downcast_ref::<&str>(), Some(&"observer"));
    drop(failure);

    // A listener the observer adds and withdraws again retires with the round: its capture's
    // panicking `Drop` runs after the observer has finished, as the round's failure.
    struct PanicsOnDrop;
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("capture");
        }
    }
    let fresh = ChangeNotifier::new();
    let finished = Cell::new(false);
    let mut recovery = PanicRecovery::new();
    fresh.notify_listeners_with_recovery_before(&mut recovery.scope(), || {
        let capture = PanicsOnDrop;
        let listening = fresh.listen(Rc::new(move || {
            let _capture = &capture;
        }));
        listening.detach();
        finished.set(true);
    });
    assert!(finished.get(), "the withdrawal did not unwind the observer");
    let failure = recovery
        .into_failure()
        .expect("the capture's panic is the round's failure");
    assert_eq!(failure.payload().downcast_ref::<&str>(), Some(&"capture"));
    drop(failure);
}

/// A joined subscription owns both registrations on every exit: dropping or
/// detaching it withdraws both, forgetting it keeps both, and a withdrawal
/// whose capture panics still withdraws the other half before the first
/// failure resumes.
#[test]
fn a_joined_subscription_owns_both_registrations() {
    let first = ChangeNotifier::new();
    let second = ChangeNotifier::new();
    let joined = |first: &ChangeNotifier, second: &ChangeNotifier| {
        Subscription::joined(first.listen(Rc::new(|| {})), second.listen(Rc::new(|| {})))
    };

    drop(joined(&first, &second));
    assert!(!first.has_listeners() && !second.has_listeners(), "drop");

    joined(&first, &second).detach();
    assert!(!first.has_listeners() && !second.has_listeners(), "detach");

    joined(&first, &second).forget();
    assert!(first.has_listeners() && second.has_listeners(), "forget");

    let first = ChangeNotifier::new();
    let second = ChangeNotifier::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let bomb = Bomb {
        drops: Arc::clone(&drops),
        message: "first withdrawal failure",
    };
    let pair = Subscription::joined(
        first.listen(Rc::new(move || {
            let _ = &bomb;
        })),
        second.listen(Rc::new(|| {})),
    );
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(pair)))
        .expect_err("the first withdrawal's failure resumes");
    assert_eq!(
        flui_foundation::panic::payload_text(&*failure),
        Some("first withdrawal failure")
    );
    flui_foundation::panic::discard_payload(failure);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(!first.has_listeners(), "the failing half was withdrawn");
    assert!(
        !second.has_listeners(),
        "the other half was withdrawn after the failure"
    );
}

/// A clone is the same notifier; another is not, listened to or not.
#[test]
fn a_notifier_is_the_same_as_itself_and_its_clones() {
    let [one, other] = std::array::from_fn(|_| ChangeNotifier::new());
    assert!(one.is_same(&one) && !one.is_same(&other));
    let clone = one.clone();
    assert!(one.is_same(&clone) && clone.is_same(&one));
    assert!(!clone.is_same(&other) && !other.is_same(&clone));
    let another = other.clone();
    assert!(!clone.is_same(&another) && another.is_same(&other));
}
