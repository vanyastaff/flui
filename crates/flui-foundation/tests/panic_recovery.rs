//! Failure provenance and payload custody through the owner recovery interface.

use flui_foundation::Notifier;
use flui_foundation::panic::{FailureClass, PanicRecovery};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn a_nested_delivery_keeps_the_first_failure_and_later_computation() {
    let notifier = Notifier::<()>::new();
    let _failing = notifier.subscribe(Rc::new(|()| panic!("first delivery")));
    let tail = Rc::new(Cell::new(false));
    let delivered = Rc::clone(&tail);
    let _tail = notifier.subscribe(Rc::new(move |()| delivered.set(true)));
    let mut recovery = PanicRecovery::new();
    assert!(
        recovery
            .scope()
            .run_classified(FailureClass::Delivery, |scope| {
                notifier.notify_with_recovery(&(), scope);
            })
    );
    assert!(tail.get(), "the live notification tail completes");
    assert!(
        !recovery
            .scope()
            .run_classified(FailureClass::Computation, |_| {
                panic!("later computation");
            })
    );
    assert_eq!(recovery.first_failure_class(), Some(FailureClass::Delivery));
    assert_eq!(
        recovery.blocking_failure_class(),
        Some(FailureClass::Computation)
    );
    let failure = recovery
        .into_failure()
        .expect("the owner receives its failure");
    assert_eq!(
        failure.payload().downcast_ref::<&str>(),
        Some(&"first delivery")
    );
    assert_eq!(failure.class(), FailureClass::Delivery);
    assert_eq!(failure.blocking_class(), Some(FailureClass::Computation));
    drop(failure);
}

fn computation_remains_authoritative_before_delivery() {
    let mut recovery = PanicRecovery::new();
    recovery
        .scope()
        .run_classified(FailureClass::Computation, |_| {
            panic!("first computation");
        });
    recovery
        .scope()
        .run_classified(FailureClass::Delivery, |_| {
            panic!("later delivery");
        });
    let failure = recovery.into_failure().expect("first failure");
    assert_eq!(failure.class(), FailureClass::Computation);
    assert_eq!(failure.blocking_class(), Some(FailureClass::Computation));
    assert_eq!(
        failure.payload().downcast_ref::<&str>(),
        Some(&"first computation")
    );
}

struct HostileDrop(Arc<AtomicUsize>);

impl Drop for HostileDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
        panic!("opaque ownership retirement");
    }
}

/// An opaque panic payload that counts its destruction.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn unproved_retirement_does_not_inherit_a_delivery_claim() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut recovery = PanicRecovery::new();
    recovery
        .scope()
        .run_classified(FailureClass::Delivery, |scope| {
            scope.retire(HostileDrop(Arc::clone(&drops)));
        });
    let failure = recovery.into_failure().expect("retirement failure");
    assert_eq!(failure.class(), FailureClass::Unknown);
    assert_eq!(failure.blocking_class(), Some(FailureClass::Unknown));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

fn notification_capture_retirement(class: FailureClass) {
    let notifier = Rc::new(Notifier::<()>::new());
    let identity = Rc::new(Cell::new(None::<flui_foundation::Subscription>));
    let callback_identity = Rc::clone(&identity);
    let drops = Arc::new(AtomicUsize::new(0));
    let capture = HostileDrop(Arc::clone(&drops));
    identity.set(Some(notifier.subscribe(Rc::new(move |()| {
        let _capture = &capture;
        callback_identity
            .take()
            .expect("live callback identity")
            .detach();
    }))));
    let delivered = Rc::new(Cell::new(0));
    let tail = Rc::clone(&delivered);
    let _tail = notifier.subscribe(Rc::new(move |()| tail.set(tail.get() + 1)));
    let mut recovery = PanicRecovery::new();
    assert!(recovery.scope().run_classified(class, |scope| {
        notifier.notify_with_recovery(&(), scope);
    }));
    assert_eq!(delivered.get(), 1, "the live notification tail delivers");
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    let receipt = recovery.into_failure().expect("capture retirement failure");
    assert_eq!(receipt.class(), class);
    assert_eq!(
        receipt.blocking_class(),
        (class != FailureClass::Delivery).then_some(class)
    );
    assert_eq!(
        receipt.payload().downcast_ref::<&str>(),
        Some(&"opaque ownership retirement")
    );
    drop(receipt);
    notifier.notify(&());
    assert_eq!(delivered.get(), 2, "the next notification remains usable");
}

fn committed_notification_retirement_preserves_delivery_proof() {
    notification_capture_retirement(FailureClass::Delivery);
}

fn computation_notification_retirement_preserves_computation_proof() {
    notification_capture_retirement(FailureClass::Computation);
}

fn unclassified_notification_retirement_stays_unknown() {
    notification_capture_retirement(FailureClass::Unknown);
}

fn an_inherited_failure_keeps_local_annotation_without_rethrowing_it() {
    let mut recovery = PanicRecovery::new();
    recovery.inherit_failure();
    assert!(
        !recovery.scope().run_classified(FailureClass::Unknown, |_| {
            panic!("local query failure");
        })
    );
    let receipt = recovery
        .into_failure()
        .expect("local query remains diagnosable");
    assert_eq!(receipt.class(), FailureClass::Unknown);
    assert_eq!(
        receipt.payload().downcast_ref::<&str>(),
        Some(&"local query failure")
    );
    drop(receipt);

    let mut inherited = PanicRecovery::new();
    inherited.inherit_failure();
    inherited
        .scope()
        .run_classified(FailureClass::Unknown, |_| {
            panic!("secondary annotation");
        });
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inherited.finish())).is_ok(),
        "finishing must preserve the enclosing failure's authority"
    );
}

fn a_nested_channel_latch_does_not_demote_its_owners_original_failure() {
    let notifier = Rc::new(Notifier::<()>::new());
    let _failing = notifier.subscribe(Rc::new(|()| panic!("first channel failure")));
    let reenter = Rc::new(Cell::new(true));
    let nested = Rc::downgrade(&notifier);
    notifier.add_with_recovery(Rc::new(move |(), scope| {
        if reenter.replace(false) {
            nested
                .upgrade()
                .expect("notification owner")
                .notify_with_recovery(&(), scope);
        }
    }));
    let delivered = Rc::new(Cell::new(0));
    let tail = Rc::clone(&delivered);
    let _tail = notifier.subscribe(Rc::new(move |()| tail.set(tail.get() + 1)));
    let mut recovery = PanicRecovery::new();
    recovery
        .scope()
        .run_classified(FailureClass::Delivery, |scope| {
            notifier.notify_with_recovery(&(), scope);
        });
    assert_eq!(
        delivered.get(),
        2,
        "the nested and outer live tails deliver"
    );
    let original = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recovery.finish()))
        .expect_err("the owner's original failure remains authoritative");
    assert_eq!(
        original.downcast_ref::<&str>(),
        Some(&"first channel failure")
    );
}

fn forwarded_receipt_authority(source_inherited: bool, receiver_inherited: bool) {
    let mut source = PanicRecovery::new();
    if source_inherited {
        source.inherit_failure();
    }
    source.scope().run_classified(FailureClass::Unknown, |_| {
        panic!("relayed captured failure");
    });
    let receipt = source.into_failure().expect("captured relay receipt");
    let mut receiver = PanicRecovery::new();
    if receiver_inherited {
        receiver.inherit_failure();
    }
    receiver.scope().capture_failure(receipt);
    assert_eq!(receiver.first_failure_class(), Some(FailureClass::Unknown));
    assert_eq!(
        receiver.blocking_failure_class(),
        Some(FailureClass::Unknown)
    );
    // A subsequent channel's failure signal cannot change earlier authority.
    receiver.inherit_failure();
    receiver
        .scope()
        .run_classified(FailureClass::Delivery, |_| {
            panic!("later callback delivery");
        });
    let finished = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| receiver.finish()));
    if source_inherited || receiver_inherited {
        assert!(
            finished.is_ok(),
            "an enclosing earlier failure stays authoritative"
        );
    } else {
        let original = finished.expect_err("the relayed original remains authoritative");
        assert_eq!(
            original.downcast_ref::<&str>(),
            Some(&"relayed captured failure")
        );
    }
}

fn an_authoritative_receipt_precedes_a_later_callback_failure() {
    forwarded_receipt_authority(false, false);
}

fn an_inherited_receipt_never_acquires_standalone_authority() {
    forwarded_receipt_authority(true, false);
}

fn a_receiver_with_an_earlier_inherited_failure_keeps_outer_authority() {
    forwarded_receipt_authority(false, true);
}

fn a_receipt_keeps_blocking_evidence_separate_from_its_first_payload() {
    let mut source = PanicRecovery::new();
    source
        .scope()
        .run_classified(FailureClass::Delivery, |_| panic!("relayed first notice"));
    source.scope().run_classified(FailureClass::Unknown, |_| {
        panic!("relayed later retirement")
    });
    let receipt = source.into_failure().expect("mixed relay receipt");
    let mut receiver = PanicRecovery::new();
    receiver.scope().capture_failure(receipt);
    receiver
        .scope()
        .run_classified(FailureClass::Computation, |_| {
            panic!("receiver later computation");
        });
    assert_eq!(receiver.first_failure_class(), Some(FailureClass::Delivery));
    assert_eq!(
        receiver.blocking_failure_class(),
        Some(FailureClass::Unknown)
    );
    let original = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| receiver.finish()))
        .expect_err("the first notice retains its original payload");
    assert_eq!(
        original.downcast_ref::<&str>(),
        Some(&"relayed first notice")
    );
}

fn a_later_opaque_receipt_keeps_the_first_cause_and_adds_its_blocker() {
    let drops = Arc::new(AtomicUsize::new(0));
    let captured = Arc::clone(&drops);
    let mut source = PanicRecovery::new();
    source.scope().run_classified(FailureClass::Unknown, |_| {
        std::panic::panic_any(Counted(captured));
    });
    let receipt = source.into_failure().expect("opaque relay receipt");
    let mut receiver = PanicRecovery::new();
    receiver
        .scope()
        .run_classified(FailureClass::Delivery, |_| panic!("earlier owner notice"));
    receiver.scope().capture_failure(receipt);
    let original = receiver.into_failure().expect("the earlier owner failure");
    assert_eq!(original.class(), FailureClass::Delivery);
    assert_eq!(original.blocking_class(), Some(FailureClass::Unknown));
    assert_eq!(
        original.payload().downcast_ref::<&str>(),
        Some(&"earlier owner notice")
    );
    drop(original);
    assert_eq!(
        drops.load(Ordering::Relaxed),
        1,
        "the later opaque payload is dropped, not retained"
    );
}

fn an_inherited_opaque_receipt_finishes_without_a_new_unwind() {
    let drops = Arc::new(AtomicUsize::new(0));
    let captured = Arc::clone(&drops);
    let mut source = PanicRecovery::new();
    source.inherit_failure();
    source.scope().run_classified(FailureClass::Unknown, |_| {
        std::panic::panic_any(Counted(captured));
    });
    let receipt = source.into_failure().expect("inherited opaque receipt");
    let mut receiver = PanicRecovery::new();
    receiver.scope().capture_failure(receipt);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| receiver.finish())).is_ok(),
        "inherited ownership cannot become a new unwind"
    );
    assert_eq!(
        drops.load(Ordering::Relaxed),
        1,
        "the inherited opaque payload is dropped, not retained"
    );
}

struct CountedRetirement(Arc<AtomicUsize>);

impl Drop for CountedRetirement {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// ADR-0281 §3: after a caught failure a retired value is destroyed, not
/// leaked, and a destructor that panics there competes without replacing
/// the first failure.
fn a_value_retired_after_a_caught_failure_is_destroyed_under_containment() {
    let healthy = Arc::new(AtomicUsize::new(0));
    let hostile = Arc::new(AtomicUsize::new(0));
    let mut recovery = PanicRecovery::new();
    recovery.run(|| panic!("first failure"));
    assert!(recovery.has_failure());
    recovery.retire(CountedRetirement(Arc::clone(&healthy)));
    assert_eq!(
        healthy.load(Ordering::Relaxed),
        1,
        "a value retired after a caught failure is dropped"
    );
    recovery.retire(HostileDrop(Arc::clone(&hostile)));
    assert_eq!(
        hostile.load(Ordering::Relaxed),
        1,
        "its destructor ran under containment"
    );
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recovery.finish()))
        .expect_err("the first failure resumes");
    assert_eq!(
        resumed.downcast_ref::<&str>(),
        Some(&"first failure"),
        "the competing destructor panic does not replace the first failure"
    );
}

/// ADR-0281 §3: a later callback's payload whose destructor panics is
/// discarded under containment, so the next callback still runs and the
/// first failure is the one resumed.
fn a_later_payload_with_a_panicking_destructor_is_contained() {
    let hostile = Arc::new(AtomicUsize::new(0));
    let ran = Arc::new(AtomicUsize::new(0));
    let mut recovery = PanicRecovery::new();
    recovery.run(|| panic!("first failure"));
    let payload = HostileDrop(Arc::clone(&hostile));
    recovery.run(move || std::panic::panic_any(payload));
    recovery.run(|| {
        ran.fetch_add(1, Ordering::Relaxed);
    });
    assert_eq!(
        hostile.load(Ordering::Relaxed),
        1,
        "the payload was destroyed"
    );
    assert_eq!(ran.load(Ordering::Relaxed), 1, "the next callback ran");
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| recovery.finish()))
        .expect_err("the first failure resumes");
    assert_eq!(resumed.downcast_ref::<&str>(), Some(&"first failure"));

    let folded = Arc::new(AtomicUsize::new(0));
    let mut first = flui_foundation::panic::FirstPanic::default();
    first.contain(|| panic!("first failure"));
    let payload = HostileDrop(Arc::clone(&folded));
    first.contain(move || std::panic::panic_any(payload));
    assert_eq!(
        folded.load(Ordering::Relaxed),
        1,
        "fold destroyed the later payload"
    );
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| first.resume()))
        .expect_err("the first failure resumes");
    assert_eq!(resumed.downcast_ref::<&str>(), Some(&"first failure"));
}

/// ADR-0281 §3: a value destroyed after a caught failure that stays the
/// first one is dropped, and its destructor's panic is discarded.
fn drop_contained_destroys_the_value_and_discards_its_panic() {
    let hostile = Arc::new(AtomicUsize::new(0));
    let value = HostileDrop(Arc::clone(&hostile));
    let returned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        flui_foundation::panic::drop_contained(value);
    }));
    assert!(returned.is_ok(), "the destructor's panic is discarded");
    assert_eq!(
        hostile.load(Ordering::Relaxed),
        1,
        "the value was destroyed"
    );
}

/// One `FirstPanic` folded into another keeps the earlier one's panic and
/// discards the later; `held` reports the kept payload before it resumes.
fn an_absorbed_first_panic_keeps_the_earlier_failure() {
    let mut first = flui_foundation::panic::FirstPanic::new();
    assert!(!first.is_held(), "nothing is held yet");
    let mut later = flui_foundation::panic::FirstPanic::new();
    later.contain(|| panic!("later failure"));
    let mut earlier = flui_foundation::panic::FirstPanic::new();
    earlier.contain(|| panic!("earlier failure"));
    first.absorb(earlier);
    let discarded = Arc::new(AtomicUsize::new(0));
    let payload = HostileDrop(Arc::clone(&discarded));
    later.contain(move || std::panic::panic_any(payload));
    assert_eq!(
        discarded.load(Ordering::Relaxed),
        1,
        "a panic after the held one is destroyed"
    );
    first.absorb(later);
    assert!(first.is_held(), "the earlier failure is held");
    assert_eq!(
        first
            .held()
            .and_then(|payload| payload.downcast_ref::<&str>()),
        Some(&"earlier failure"),
        "the earlier failure is the one held"
    );
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| first.resume()))
        .expect_err("the held failure resumes");
    assert_eq!(resumed.downcast_ref::<&str>(), Some(&"earlier failure"));
}

/// ADR-0281 §3: a value a `FirstPanic` retires is destroyed under its
/// containment. A destructor that panics after a held failure is discarded
/// and the earlier failure stays held; one that panics when none is held
/// becomes the held failure.
fn a_first_panic_retires_a_value_under_containment() {
    let hostile = Arc::new(AtomicUsize::new(0));
    let mut first = flui_foundation::panic::FirstPanic::new();
    first.contain(|| panic!("first failure"));
    first.retire(HostileDrop(Arc::clone(&hostile)));
    assert_eq!(
        hostile.load(Ordering::Relaxed),
        1,
        "the retired value was destroyed"
    );
    assert_eq!(
        first
            .held()
            .and_then(|payload| payload.downcast_ref::<&str>()),
        Some(&"first failure"),
        "the destructor's panic does not replace the earlier failure"
    );
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| first.resume()))
        .expect_err("the first failure resumes");
    assert_eq!(resumed.downcast_ref::<&str>(), Some(&"first failure"));

    let healthy = Arc::new(AtomicUsize::new(0));
    let mut first = flui_foundation::panic::FirstPanic::new();
    first.retire(CountedRetirement(Arc::clone(&healthy)));
    assert_eq!(
        healthy.load(Ordering::Relaxed),
        1,
        "a healthy value is dropped"
    );
    assert!(!first.is_held(), "a healthy destructor holds nothing");
    first.retire(HostileDrop(Arc::clone(&hostile)));
    assert_eq!(
        hostile.load(Ordering::Relaxed),
        2,
        "the second retired value was destroyed"
    );
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| first.resume()))
        .expect_err("the destructor's panic is the held failure");
    assert_eq!(
        resumed.downcast_ref::<&str>(),
        Some(&"opaque ownership retirement")
    );
}

/// A `FirstPanic` resumed from a `Drop` that an earlier failure's unwind
/// runs discards what it holds: the unwinding failure is the first one, and
/// raising out of that destructor would abort (ADR-0281 §1).
fn a_first_panic_resumed_during_an_unwind_discards_what_it_holds() {
    struct ResumesOnDrop(Arc<AtomicUsize>);
    impl Drop for ResumesOnDrop {
        fn drop(&mut self) {
            let mut first = flui_foundation::panic::FirstPanic::new();
            first.contain(|| panic!("later failure"));
            first.resume();
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let resumed = Arc::new(AtomicUsize::new(0));
    let guard = ResumesOnDrop(Arc::clone(&resumed));
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard;
        panic!("first failure");
    }))
    .expect_err("the first failure unwinds");
    assert_eq!(unwound.downcast_ref::<&str>(), Some(&"first failure"));
    assert_eq!(resumed.load(Ordering::Relaxed), 1, "resume returned");
}

/// `catch` hands back the closure's value, or a `CaughtPanic` that reads,
/// raises and converts the payload it always holds; dropped, it destroys
/// the payload under containment.
fn a_caught_panic_holds_its_payload_until_raised_or_dropped() {
    use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};

    assert_eq!(
        catch(|| 7).ok(),
        Some(7),
        "a run that returns hands back its value"
    );

    let caught = catch(|| panic!("caught failure")).expect_err("the panic is caught");
    assert_eq!(caught.text(), Some("caught failure"));
    assert_eq!(
        format!("{caught:?}"),
        r#"CaughtPanic { text: Some("caught failure"), location: None }"#,
        "its debug form names the payload's text"
    );
    let raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| caught.raise()))
        .expect_err("raise resumes the caught panic");
    assert_eq!(raised.downcast_ref::<&str>(), Some(&"caught failure"));

    let destroyed = Arc::new(AtomicUsize::new(0));
    let payload = HostileDrop(Arc::clone(&destroyed));
    let hostile = catch(move || std::panic::panic_any(payload)).expect_err("caught");
    assert_eq!(hostile.text(), None, "an opaque payload has no text");
    drop(hostile);
    assert_eq!(
        destroyed.load(Ordering::Relaxed),
        1,
        "dropping a caught panic destroys its payload, contained"
    );

    let mut first = FirstPanic::from(catch(|| panic!("earlier")).expect_err("caught"));
    first.contain(|| panic!("later"));
    let kept: CaughtPanic = first.into_caught().expect("the earlier panic is held");
    assert_eq!(
        kept.text(),
        Some("earlier"),
        "a converted panic stays first"
    );
    assert!(
        FirstPanic::new().into_caught().is_none(),
        "an empty collector holds nothing"
    );
}

#[test]
fn recovery_preserves_provenance_and_owned_failure() {
    crate::run_table(&[
        (
            "caught panic",
            a_caught_panic_holds_its_payload_until_raised_or_dropped,
        ),
        (
            "nested delivery then computation",
            a_nested_delivery_keeps_the_first_failure_and_later_computation,
        ),
        (
            "computation then delivery",
            computation_remains_authoritative_before_delivery,
        ),
        (
            "retirement after a caught failure",
            a_value_retired_after_a_caught_failure_is_destroyed_under_containment,
        ),
        (
            "later payload with a panicking destructor",
            a_later_payload_with_a_panicking_destructor_is_contained,
        ),
        (
            "contained drop of a panicking destructor",
            drop_contained_destroys_the_value_and_discards_its_panic,
        ),
        (
            "first panic resumed during an unwind",
            a_first_panic_resumed_during_an_unwind_discards_what_it_holds,
        ),
        (
            "absorbed first panic",
            an_absorbed_first_panic_keeps_the_earlier_failure,
        ),
        (
            "first panic retirement",
            a_first_panic_retires_a_value_under_containment,
        ),
        (
            "unproved retirement",
            unproved_retirement_does_not_inherit_a_delivery_claim,
        ),
        (
            "committed notification retirement",
            committed_notification_retirement_preserves_delivery_proof,
        ),
        (
            "computation notification retirement",
            computation_notification_retirement_preserves_computation_proof,
        ),
        (
            "unclassified notification retirement",
            unclassified_notification_retirement_stays_unknown,
        ),
        (
            "inherited local annotation",
            an_inherited_failure_keeps_local_annotation_without_rethrowing_it,
        ),
        (
            "nested channel authority",
            a_nested_channel_latch_does_not_demote_its_owners_original_failure,
        ),
        (
            "authoritative receipt chronology",
            an_authoritative_receipt_precedes_a_later_callback_failure,
        ),
        (
            "inherited receipt authority",
            an_inherited_receipt_never_acquires_standalone_authority,
        ),
        (
            "receiving inherited authority",
            a_receiver_with_an_earlier_inherited_failure_keeps_outer_authority,
        ),
        (
            "receipt blocking evidence",
            a_receipt_keeps_blocking_evidence_separate_from_its_first_payload,
        ),
        (
            "later opaque receipt",
            a_later_opaque_receipt_keeps_the_first_cause_and_adds_its_blocker,
        ),
        (
            "inherited opaque receipt",
            an_inherited_opaque_receipt_finishes_without_a_new_unwind,
        ),
    ]);
}
