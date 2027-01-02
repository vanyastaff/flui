//! Integration tests for Element lifecycle.
//!
//! Tests the lifecycle states and transitions: Initial → Active ⇄ Inactive →
//! Defunct

use flui_foundation::sync::CrossThreadMutex;
use flui_view::LifecycleContext;
use std::future::Future;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::task::{Context, Waker};

use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::__runtime::{CloseGuardSource, LifecycleEvent, OwnerNotify, Undeliverable};
use flui_view::{BuildContext, IntoView, RenderView, StatefulView, View, ViewExt, ViewState};
use flui_view::{CloseChanged, CloseGuard, CloseHold, CloseReason, PendingClose, StaleClose};

// ============================================================================
// Test Views with lifecycle tracking
// ============================================================================

/// A true tree leaf — renders directly, with no further `build()` in the
/// chain. `TrackingView` above deliberately can't serve this role: its own
/// `build()` returns `self.clone().boxed()`, an intentionally self-
/// referential fixture (never driven through `build_scope` by the tests
/// that use it) that would recurse forever if it were.
#[derive(Clone)]
struct LeafView;

impl RenderView for LeafView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for LeafView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

#[derive(Clone)]
struct LifecycleTrackingView {
    disposed: Arc<AtomicBool>,
    activated: Arc<AtomicUsize>,
    deactivated: Arc<AtomicUsize>,
}

struct LifecycleTrackingState {
    disposed: Arc<AtomicBool>,
    activated: Arc<AtomicUsize>,
    deactivated: Arc<AtomicUsize>,
}

impl StatefulView for LifecycleTrackingView {
    type State = LifecycleTrackingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LifecycleTrackingState {
            disposed: self.disposed.clone(),
            activated: self.activated.clone(),
            deactivated: self.deactivated.clone(),
        }
    }
}

impl ViewState<LifecycleTrackingView> for LifecycleTrackingState {
    fn build(&self, _view: &LifecycleTrackingView, _ctx: &dyn BuildContext) -> impl IntoView {
        LeafView.boxed()
    }

    fn activate(&mut self) {
        self.activated.fetch_add(1, Ordering::SeqCst);
    }

    fn deactivate(&mut self) {
        self.deactivated.fetch_add(1, Ordering::SeqCst);
    }

    fn dispose(&mut self) {
        self.disposed.store(true, Ordering::SeqCst);
    }
}

impl View for LifecycleTrackingView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

// ============================================================================
// Lifecycle State Tests
// ============================================================================

// ============================================================================
// Element Lifecycle Tests
// ============================================================================

// ============================================================================
// StatefulElement Lifecycle Callbacks
// ============================================================================

#[test]
fn each_deactivation_and_activation_calls_its_hook_once() {
    let activated = Arc::new(AtomicUsize::new(0));
    let deactivated = Arc::new(AtomicUsize::new(0));
    let view = LifecycleTrackingView {
        disposed: Arc::new(AtomicBool::new(false)),
        activated: activated.clone(),
        deactivated: deactivated.clone(),
    };

    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root_id = tree.mount_root(&view.boxed(), &mut owner.element_owner_mut());
    // Drive the first build so `init_state` runs before the first
    // `deactivate`/`activate`: `StatefulBehavior::on_activate` is gated on a
    // completed `init_state`, so a mounted but never-built element never runs
    // its `activate` callback.
    owner.schedule_build_for(root_id, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    // First cycle
    tree.deactivate(root_id, &mut owner.element_owner_mut());
    tree.activate(root_id, &mut owner.element_owner_mut());

    // Second cycle
    tree.deactivate(root_id, &mut owner.element_owner_mut());
    tree.activate(root_id, &mut owner.element_owner_mut());

    // Third cycle
    tree.deactivate(root_id, &mut owner.element_owner_mut());
    tree.activate(root_id, &mut owner.element_owner_mut());

    assert_eq!(activated.load(Ordering::SeqCst), 3);
    assert_eq!(deactivated.load(Ordering::SeqCst), 3);
}

// ============================================================================
// ElementTree Lifecycle Tests
// ============================================================================

// ============================================================================
// Depth Tests
// ============================================================================

// ============================================================================
// Slot Tests
// ============================================================================

// ============================================================================
// Parent Tracking Tests
// ============================================================================

// ============================================================================
// Lifecycle Memory Layout Tests
// ============================================================================

// ============================================================================
// Thread Safety Tests
// ============================================================================

// ============================================================================
// Characterization Tests for `ElementOwner` threading
// ============================================================================
//
// These tests pin the observable mount/unmount/update invariants that the
// signature-threading refactor must preserve. They were authored BEFORE the
// `&mut ElementOwner` parameter was threaded through `ElementBase` so that any
// regression in the lifecycle FSM during the rewire is caught immediately.
//
// Invariants asserted:
// - After `mount(parent, slot)` the element transitions Initial → Active.
// - After `unmount()` the element transitions to Defunct.
// - A child mounted via `ElementTree::insert` is stored at the recorded
//   parent + slot + (parent_depth + 1).

// ============================================================================
// Close guard
// ============================================================================

// A hold is taken and released on the owner thread, where the work's
// completion is observed; none of the guard's values leaves it.
static_assertions::assert_not_impl_any!(CloseGuard: Send, Sync);
static_assertions::assert_not_impl_any!(CloseHold: Send, Sync);
static_assertions::assert_not_impl_any!(CloseChanged: Send, Sync);
// The owner-notify channel is what an IO thread signals through.
static_assertions::assert_impl_all!(OwnerNotify: Send, Sync, Clone);

const EVERY_REASON: [CloseReason; 4] = [
    CloseReason::User,
    CloseReason::Owner,
    CloseReason::Program,
    CloseReason::SessionEnd,
];

/// The events a guard signalled its owner with.
type Signals = Arc<CrossThreadMutex<Vec<LifecycleEvent>>>;

/// A source for a desktop presentation, whose platform lets the application
/// refuse every reason, recording the events it signals; `delivered` says
/// whether the owner can still be reached.
fn desktop_close_guard(delivered: bool) -> (CloseGuardSource, Signals) {
    let signals = Signals::default();
    let log = Arc::clone(&signals);
    let notify = OwnerNotify::new(move |event| {
        log.lock().push(event);
        if delivered {
            Ok(())
        } else {
            Err(Undeliverable)
        }
    });
    (CloseGuardSource::new(&EVERY_REASON, notify), signals)
}

fn due_signals(signals: &Signals) -> usize {
    signals
        .lock()
        .iter()
        .filter(|event| **event == LifecycleEvent::CloseDue)
        .count()
}

/// A close refused by holds becomes due once, when the last hold goes: the
/// owner is signalled once and its settle carries it out once, without the
/// handler being asked again.
#[test]
fn releasing_the_last_hold_queues_one_close() {
    let (source, signals) = desktop_close_guard(true);
    let guard = source.guard();
    let saving = guard.hold();
    let second = guard.hold();

    let refused = source.refuses(CloseReason::User);
    drop(saving);
    let due_while_held = due_signals(&signals);
    drop(second);

    assert_eq!(
        due_signals(&signals),
        1,
        "releasing the last hold signals the owner exactly once"
    );
    assert_eq!(due_while_held, 0, "a hold is still held, so nothing is due");
    assert!(refused, "a hold refuses the user's close");
    assert_eq!(
        source.settle().close,
        Some(CloseReason::User),
        "the close is due"
    );
    assert_eq!(source.settle().close, None, "and carried out once");
}

/// A hold whose signal panics the owner is not taken: nothing is left that no
/// value releases, and the window is not told of work it does not hold.
#[test]
fn a_hold_whose_signal_panics_is_not_left_behind() {
    let fails = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let owner = Arc::clone(&fails);
    let notify = OwnerNotify::new(move |_| {
        assert!(
            !owner.swap(false, std::sync::atomic::Ordering::SeqCst),
            "the owner's wake fails"
        );
        Ok(())
    });
    let source = CloseGuardSource::new(&EVERY_REASON, notify);
    let guard = source.guard();

    assert!(flui_foundation::panic::catch(|| guard.hold()).is_err());
    assert!(
        !source.refuses(CloseReason::User),
        "nothing holds the close"
    );
    assert_eq!(source.settle().unsaved_work, None);

    let hold = guard.hold();
    assert_eq!(source.settle().unsaved_work, Some(true));
    drop(hold);
    assert_eq!(source.settle().unsaved_work, Some(false));
}

/// A repeated request for the same reason records nothing more: resolving
/// the one record leaves none.
#[test]
fn a_repeated_request_records_one_close() {
    let (source, _signals) = desktop_close_guard(true);
    let guard = source.guard();
    let _saving = guard.hold();

    let refusals = [
        source.refuses(CloseReason::User),
        source.refuses(CloseReason::User),
    ];
    let first = guard.pending().map(PendingClose::stay_open);

    assert_eq!(first, Some(Ok(())), "one close is recorded and resolved");
    assert!(
        guard.pending().is_none(),
        "the repeated request recorded no second close"
    );
    assert_eq!(refusals, [true, true], "both requests are refused");
}

/// What each kind of hold refuses, reason by reason: a hold lets the session
/// end through, a decision refuses every reason the platform lets the
/// application refuse.
#[test]
fn a_hold_and_a_decision_refuse_by_reason() {
    fn refusals(take: fn(&CloseGuard) -> CloseHold) -> Vec<(CloseReason, bool)> {
        EVERY_REASON
            .iter()
            .map(|reason| {
                let (source, _signals) = desktop_close_guard(true);
                let _hold = take(&source.guard());
                (*reason, source.refuses(*reason))
            })
            .collect()
    }

    assert_eq!(
        refusals(CloseGuard::hold),
        [
            (CloseReason::User, true),
            (CloseReason::Owner, true),
            (CloseReason::Program, true),
            (CloseReason::SessionEnd, false),
        ],
        "a hold covers work that finishes by itself"
    );
    assert_eq!(
        refusals(CloseGuard::require_decision),
        [
            (CloseReason::User, true),
            (CloseReason::Owner, true),
            (CloseReason::Program, true),
            (CloseReason::SessionEnd, true),
        ],
        "a decision refuses every reason the platform lets the application refuse"
    );
}

/// A close recorded under a decision is carried out once the decision hold
/// is released, as a retry that succeeded releases it; resolved with
/// `stay_open` it is not, and the resolved record is stale afterwards.
#[test]
fn a_recorded_close_runs_when_the_last_hold_goes_unless_kept_open() {
    let (retried, _signals) = desktop_close_guard(true);
    let decision = retried.guard().require_decision();
    let _ = retried.refuses(CloseReason::User);
    drop(decision);
    assert_eq!(
        retried.settle().close,
        Some(CloseReason::User),
        "a successful retry releases the decision and the close runs"
    );

    let (kept, _signals) = desktop_close_guard(true);
    let guard = kept.guard();
    let decision = guard.require_decision();
    let _ = kept.refuses(CloseReason::User);
    let stale = guard.pending();
    let resolved = guard.pending().map(PendingClose::stay_open);
    drop(decision);
    assert_eq!(resolved, Some(Ok(())), "the user chose to stay");
    assert_eq!(
        kept.settle().close,
        None,
        "a close kept open is not carried out"
    );
    assert_eq!(
        stale.map(PendingClose::discard_and_close),
        Some(Err(StaleClose)),
        "a resolved record is stale"
    );
}

/// A cancelled log-off withdraws its own recorded close and nothing else:
/// the user's close, recorded earlier, still waits for a decision.
#[test]
fn a_cancelled_logoff_withdraws_only_the_session_entry() {
    let (source, signals) = desktop_close_guard(true);
    let guard = source.guard();
    let _unsaved = guard.require_decision();

    let user_refused = source.refuses(CloseReason::User);
    let session_refused = source.refuses(CloseReason::SessionEnd);
    source.withdraw(CloseReason::SessionEnd);

    assert_eq!(
        guard.pending().map(|pending| pending.reason()),
        Some(CloseReason::User),
        "the user's close stays recorded after the session end is withdrawn"
    );
    assert!(
        user_refused && session_refused,
        "a decision hold refuses every reason"
    );
    assert_eq!(due_signals(&signals), 0, "nothing became due");
}

/// A due close whose signal could not reach the owner is not lost: the
/// owner's next settle still finds it.
#[test]
fn an_undelivered_signal_keeps_the_due_close() {
    let (source, signals) = desktop_close_guard(false);
    let saving = source.guard().hold();
    let _ = source.refuses(CloseReason::User);
    drop(saving);

    assert_eq!(
        source.settle().close,
        Some(CloseReason::User),
        "the due close survives a failed signal"
    );
    assert_eq!(due_signals(&signals), 1, "the owner was signalled once");
}

/// The owner wakes what a settle returned, as its containment boundary does.
fn wake_on_the_owner_turn(wakers: Vec<Waker>) {
    for waker in wakers {
        waker.wake();
    }
}

/// A future taken before a close is recorded wakes neither in `refuses` nor
/// in `settle`, and once when the owner wakes what `settle` returned.
#[test]
fn a_change_recorded_under_a_hold_wakes_on_the_owner_turn() {
    let (source, signals) = desktop_close_guard(true);
    let guard = source.guard();
    let _saving = guard.hold();
    let counter = flui_foundation::testing::CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&counter));
    let mut ctx = Context::from_waker(&waker);
    let mut changed = std::pin::pin!(guard.changed());
    let pending_before = changed.as_mut().poll(&mut ctx).is_pending();

    let _ = source.refuses(CloseReason::User);
    let after_refuses = counter.count();
    let settled = source.settle();
    let after_settle = counter.count();
    wake_on_the_owner_turn(settled.wake);

    assert_eq!(
        counter.count(),
        1,
        "the owner wakes the waiter once, from what settle returned"
    );
    assert_eq!(after_refuses, 0, "nothing wakes inside the change");
    assert_eq!(after_settle, 0, "settle wakes nothing itself");
    assert!(pending_before && changed.as_mut().poll(&mut ctx).is_ready());
    assert!(
        signals.lock().contains(&LifecycleEvent::CloseChanged),
        "the change signalled the owner"
    );
}

/// A future taken after a close was recorded, across the release of the
/// last hold: the release wakes nothing, settle returns the due close with
/// the waker, and the waker wakes once the owner wakes it.
#[test]
fn a_change_taken_across_the_release_wakes_on_the_owner_turn() {
    let (source, _signals) = desktop_close_guard(true);
    let guard = source.guard();
    let saving = guard.hold();
    let _ = source.refuses(CloseReason::User);
    let counter = flui_foundation::testing::CountingWaker::new().shared();
    let waker = Waker::from(Arc::clone(&counter));
    let mut ctx = Context::from_waker(&waker);
    let mut changed = std::pin::pin!(guard.changed());
    let _ = changed.as_mut().poll(&mut ctx);

    drop(saving);
    let after_release = counter.count();
    let settled = source.settle();
    let due = settled.close;
    let after_settle = counter.count();
    wake_on_the_owner_turn(settled.wake);

    assert_eq!(
        counter.count(),
        1,
        "the owner wakes the waiter once, from what settle returned"
    );
    assert_eq!(due, Some(CloseReason::User), "the close is due");
    assert_eq!(after_release, 0, "releasing the hold wakes nothing");
    assert_eq!(after_settle, 0, "settle wakes nothing itself");
}

/// Discarding a recorded close of the window, the user's or its owner's,
/// makes it due: the owner is signalled, its settle returns the reason, and
/// the record is gone.
#[test]
fn discarding_a_recorded_close_makes_it_due() {
    for reason in [CloseReason::User, CloseReason::Owner] {
        let (source, signals) = desktop_close_guard(true);
        let guard = source.guard();
        let _unsaved = guard.require_decision();
        let refused = source.refuses(reason);
        let pending = guard.pending();
        let recorded = pending.as_ref().map(PendingClose::reason);

        let discarded = pending.map(PendingClose::discard_and_close);

        assert!(refused, "{reason:?}: the decision refuses the close");
        assert_eq!(recorded, Some(reason), "{reason:?}: recorded as asked");
        assert_eq!(discarded, Some(Ok(())), "{reason:?}: discarded");
        assert_eq!(due_signals(&signals), 1, "{reason:?}: signalled once");
        assert_eq!(
            source.settle().close,
            Some(reason),
            "{reason:?}: settle returns the discarded close for the owner to carry out"
        );
        assert!(guard.pending().is_none(), "{reason:?}: the record is gone");
    }
}

/// A resolution through an older record of a reason never touches a newer
/// record of the same reason: the user's second close, recorded after the
/// first was kept open, stays recorded.
#[test]
fn an_older_resolution_leaves_a_newer_record() {
    let (source, _signals) = desktop_close_guard(true);
    let guard = source.guard();
    let _unsaved = guard.require_decision();
    let _ = source.refuses(CloseReason::User);
    let kept = guard.pending();
    let older = guard.pending();
    let _ = kept.map(PendingClose::stay_open);

    let _ = source.refuses(CloseReason::User);
    let resolved = older.map(PendingClose::stay_open);

    assert_eq!(resolved, Some(Err(StaleClose)), "the older record is stale");
    assert_eq!(
        guard.pending().map(|pending| pending.reason()),
        Some(CloseReason::User),
        "the newer record stays"
    );
}

/// A close the application's handler kept open is recorded without a hold;
/// carried out alongside a recorded quit, the window's own close (the
/// user's or its owner's) is the one due, and a quit resolved by staying
/// open is reported as declined.
#[test]
fn a_window_close_outranks_a_recorded_quit() {
    for window_close in [CloseReason::User, CloseReason::Owner] {
        let (source, _signals) = desktop_close_guard(true);
        let guard = source.guard();
        source.record(CloseReason::Program);
        source.record(window_close);
        source.record(CloseReason::Program);
        assert!(source.is_recorded(CloseReason::Program), "{window_close:?}");

        let quit = guard.pending().expect("the quit is recorded first");
        assert_eq!(quit.reason(), CloseReason::Program, "{window_close:?}");
        assert_eq!(quit.discard_and_close(), Ok(()), "{window_close:?}");
        let settled = source.settle();
        assert_eq!(
            settled.close,
            Some(window_close),
            "the window's own close is carried out, consenting to the quit"
        );
        assert_eq!(settled.declined, [], "{window_close:?}");
        assert!(
            guard.pending().is_none(),
            "{window_close:?}: one close carries every record out"
        );
    }

    let (source, _signals) = desktop_close_guard(true);
    let guard = source.guard();
    source.record(CloseReason::Program);
    let kept = guard.pending().map(PendingClose::stay_open);
    assert_eq!(kept, Some(Ok(())));
    let settled = source.settle();
    assert_eq!(settled.close, None, "staying open carries nothing out");
    assert_eq!(settled.declined, [CloseReason::Program]);
    assert_eq!(source.settle().declined, [], "reported once");
}

/// A close the window's owner asked for is a record of its own, apart from
/// a quit's: it does not answer a quit's question, a quit asked after it
/// records its own close, and keeping the window open for the owner is
/// declined as the owner's close alone, leaving the quit's record waiting.
///
/// Fails against a guard that records the owner's close as the program's:
/// the quit finds its question answered by the owner's record, and staying
/// open for the owner declines the quit.
#[test]
fn an_owners_close_is_a_record_apart_from_a_quit() {
    let (source, _signals) = desktop_close_guard(true);
    let guard = source.guard();
    let _saving = guard.hold();

    let owner_refused = source.refuses(CloseReason::Owner);
    let quit_answered_early = source.is_recorded(CloseReason::Program);
    let quit_refused = source.refuses(CloseReason::Program);
    let owners = guard.pending().expect("the owner's close is recorded");
    assert_eq!(owners.reason(), CloseReason::Owner, "recorded first");
    assert_eq!(owners.stay_open(), Ok(()));
    let settled = source.settle();

    assert!(owner_refused && quit_refused, "a hold refuses both");
    assert!(
        !quit_answered_early,
        "the owner's record does not answer the quit"
    );
    assert_eq!(settled.close, None, "staying open carries nothing out");
    assert_eq!(
        settled.declined,
        [CloseReason::Owner],
        "only the owner's close is declined"
    );
    assert_eq!(
        guard.pending().map(|pending| pending.reason()),
        Some(CloseReason::Program),
        "the quit's record still waits"
    );
}
