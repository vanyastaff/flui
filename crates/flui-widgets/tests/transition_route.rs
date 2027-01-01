//! Tests for the private `TransitionRoute`, reached through the temporary
//! `flui_widgets::__test_access` path (ADR-0083 §4).
//!
//! # Scenarios
//!
//! The secondary animation is dismissed when the next route finishes its pop,
//! when it is removed, after train hopping finishes and pops, and when train
//! hopping is interrupted. Expected values are fixed by the documented
//! contract, not by running this code.
//!
//! Most of these drive the transition by hand with `set_value` — which is
//! deterministic, and is what makes the status-change handler's four arms
//! individually testable — rather than by awaiting the `AnimationRunFuture`
//! `did_push` returns (ADR-0064). A handful that need the run to have real,
//! not-yet-covered distance left (so a `reverse()` cannot collapse
//! synchronously to `ReverseSettled`) pump the clock of the window instead; those say so.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use flui_animation::{Animation, AnimationRegistry, AnimationStatus};
use flui_view::prelude::*;

use flui_view::environment::AnimationRegistryScope;
use flui_widgets::__test_access::{Navigator, NavigatorHandle, SimpleRoute};
use flui_widgets::__test_access::{
    NavigatorProbe as _, RouteLifecycle, TransitionHandle, TransitionRoute,
};
use flui_widgets::SizedBox;

use flui_testing::scenario::Tester;

// ============================================================================
// HELPERS
// ============================================================================

const DURATION: Duration = Duration::from_millis(300);

/// A leaf-content transition route, plus a handle to drive its controller.
fn transition(name: &'static str) -> (TransitionRoute<i32>, TransitionHandle) {
    transition_with_duration(name, DURATION)
}

/// Like [`transition`], with an explicit transition duration — for the
/// zero-duration synchronous-settle coverage (issue #1171), which needs a
/// duration `transition`'s fixed [`DURATION`] cannot give it.
fn transition_with_duration(
    name: &'static str,
    duration: Duration,
) -> (TransitionRoute<i32>, TransitionHandle) {
    let route = TransitionRoute::<i32>::new(duration, move |_ctx| {
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
    .named(name);
    let handle = route.handle();
    (route, handle)
}

/// A navigator seeded with a plain first route.
fn navigator() -> (NavigatorHandle, Tester) {
    let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    handle.seed_initial(SimpleRoute::<i32>::new(|_ctx| {
        SizedBox::new(10.0, 10.0).into_view().boxed()
    }));
    let t = Tester::mount(Navigator::new(handle.clone()));
    (handle, t)
}

/// Drive a controller to `ForwardSettled` (entrance finished).
///
/// `set_value` **cancels** the active run rather than completing its
/// `AnimationRunFuture` — this helper drives `status`, not the future. A test that
/// needs the future to resolve `Ok(())` through natural completion drives a
/// real `AnimationRegistry` instead.
fn complete(handle: &TransitionHandle) {
    let controller = handle.controller().expect("install created the controller");
    controller.set_value(1.0).expect("no build is running");
    assert_eq!(controller.status(), AnimationStatus::ForwardSettled);
    handle.drain_pending_statuses();
}

/// Drive a controller to `ReverseSettled` (exit finished).
fn dismiss(handle: &TransitionHandle) {
    let controller = handle.controller().expect("install created the controller");
    controller.set_value(0.0).expect("no build is running");
    assert_eq!(controller.status(), AnimationStatus::ReverseSettled);
    handle.drain_pending_statuses();
}

// ============================================================================
// LIFECYCLE
// ============================================================================

/// `didPush` drives the controller forward and the entry parks in `Pushing` until
/// the controller reports `ForwardSettled`.
///
/// Red-check: return `PushCompletion::Immediate` from `TransitionRoute::did_push`.
/// ```diff
/// src/navigator/transition_route.rs
/// -        PushCompletion::Animating(future)
/// +        let _ = future;
/// +        PushCompletion::Immediate
/// ```
#[test]
pub(crate) fn push_transition_parks_the_entry_in_pushing_until_the_controller_completes() {
    let (navigator_handle, mut t) = navigator();
    let (route, animation) = transition("second");
    let top = {
        let _result = navigator_handle.push(route);
        navigator_handle.current().expect("a top route")
    };
    t.pump_for(Duration::ZERO);

    assert_eq!(
        navigator_handle.route_state(top),
        Some(RouteLifecycle::Pushing),
        "the entrance transition is still running"
    );
    assert_eq!(navigator_handle.route_ids().len(), 2);

    complete(&animation);
    t.pump_for(Duration::ZERO);

    assert_eq!(
        navigator_handle.route_state(top),
        Some(RouteLifecycle::Idle),
        "the completed transition settled the entry"
    );
    t.finish();
}

/// Popping a route while its own entrance is still animating cancels that
/// push's `AnimationRunFuture` **inside the flush that runs `did_pop`**: `did_pop`
/// calls `reverse()`, which — as a run-starting method — displaces and
/// cancels the still-pending `forward()` run before starting the new one, and
/// the controller delivers synchronously, so the continuation
/// `NavigatorShared::apply` registered on that run fires right there, mid-flush.
/// No deadlock (the continuation only touches the command queue and
/// `settle_wake`, never the history), and the entry ends `Popping`, not
/// resurrected to `Idle`: by the time the queued `RouteCommand::PushCompleted`
/// is drained, the entry has already moved on.
///
/// Needs a clock that ticks: popping at `value == 0` (this file's usual
/// hand-driven setup, which never advances the controller) would let
/// `reverse()` collapse straight to `ReverseSettled` — an already-dismissed
/// controller finalizing synchronously, a different shape from this one — so
/// this pumps the entrance to its midpoint first, leaving `reverse()` real
/// distance to cover.
///
/// Red-check: drop the `entry.state == RouteLifecycle::Pushing` guard in
/// `RouteHistory::apply_pending_commands`'s `PushCompleted` arm — the stale
/// command resurrects the entry to `Idle` instead of leaving it `Popping`.
/// ```diff
/// src/navigator/history.rs
/// -                        && entry.state == RouteLifecycle::Pushing
/// ```
#[test]
pub(crate) fn pop_mid_push_cancels_the_push_future_inside_the_flush_and_ends_popping() {
    let navigator_handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator_handle.seed_initial(SimpleRoute::<i32>::new(|_ctx| {
        SizedBox::new(10.0, 10.0).into_view().boxed()
    }));
    let mut t = Tester::mount(Navigator::new(navigator_handle.clone()));

    let (route, _animation) = transition("second");
    navigator_handle.push(route);
    let top = navigator_handle.current().expect("a top route");

    // The first pump after a run starts only anchors `t = 0` for the
    // registry's per-run clock (`AnimationRegistry`'s own doc); a second pump is what
    // actually advances it.
    t.pump_for(Duration::ZERO);
    // Halfway through the 300ms entrance: `Forward`, not yet `ForwardSettled` —
    // `reverse()` below has real distance to cover.
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        navigator_handle.route_state(top),
        Some(RouteLifecycle::Pushing),
        "the entrance transition is still running"
    );

    // The pop's own flush runs `did_pop` -> `reverse()`, which cancels the
    // still-pending push run synchronously, mid-flush. No hang: nextest's
    // per-test timeout would catch one.
    assert!(navigator_handle.pop());

    assert_eq!(
        navigator_handle.route_state(top),
        Some(RouteLifecycle::Popping),
        "canceled by the pop, but popping — not resurrected to idle"
    );
    t.finish();
}

#[test]
pub(crate) fn scope_replacement_moves_an_existing_route_without_restarting_it() {
    let mut t = Tester::mount(SizedBox::shrink());
    let old = t.platform().animation_registry();
    let new = AnimationRegistry::new();
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<i32>::new(|_ctx| {
        SizedBox::new(10.0, 10.0).into_view().boxed()
    }));
    let tree = |animation_registry| {
        AnimationRegistryScope::new(animation_registry, Navigator::new(navigator.clone()))
    };
    t.replace_root(tree(old.clone()));
    let (route, animation) = transition("second");
    navigator.push(route);
    let controller = animation.controller().expect("installed controller");
    t.pump_for(Duration::ZERO);
    t.pump_for(Duration::from_millis(90));
    let before = controller.value();
    assert!(before > 0.0 && before < 1.0);

    t.replace_root(tree(new.clone()));
    assert!(old.is_empty(), "the existing route releases its old clock");
    assert_eq!(new.len(), 1, "the existing route acquires the new clock");
    let _clocked = old.attach_child(&new).expect("a scope of the window");
    t.pump_for(Duration::ZERO);
    assert_eq!(
        controller.value(),
        before,
        "rebinding preserves the sampled elapsed time"
    );
    t.pump_for(Duration::from_millis(30));
    assert!(
        controller.value() > before,
        "the new clock advances the existing run"
    );

    t.replace_root(SizedBox::shrink());
    assert!(
        new.is_empty(),
        "unmount withdraws the route's registry seat"
    );
    t.finish();
}

// ============================================================================
// SECONDARY ANIMATION
// ============================================================================

// ============================================================================
// TRAIN HOPPING
// ============================================================================

/// The `Mutex` in `TransitionInner` must never be held across a `RouteBinding`
/// call: `binding.finalize()` runs `wake`, which `try_lock`s the history. A
/// deadlock here would be a hang, not a failure.
///
/// This is a smoke test rather than an assertion — it completes, or nextest's
/// timeout catches it.
#[test]
pub(crate) fn status_listener_does_not_hold_a_lock_across_the_binding_call() {
    let (navigator_handle, mut t) = navigator();
    let (route, animation) = transition("second");
    navigator_handle.push(route);
    complete(&animation);
    t.pump_for(Duration::ZERO);
    navigator_handle.pop();
    dismiss(&animation);
    t.pump_for(Duration::ZERO);
    assert_eq!(navigator_handle.route_ids().len(), 1);
    t.finish();
}

// ============================================================================
// `pop_paced` — gesture pacing rides the pop command, no stored field
// ============================================================================

// ============================================================================
// OWNERSHIP
// ============================================================================

/// A route left mid-hop and dropped without `dispose` frees its secondary
/// proxy: the hop's switch callback must not keep the proxy alive through the
/// switch the proxy itself parents (`proxy -> switch -> callback -> proxy`).
///
/// Red-check: capture `self.inner` strongly instead of a `Weak` in the `on_switched` callback of
/// `TransitionRoute::update_secondary_animation`.
/// ```diff
/// src/navigator/transition_route.rs
/// -            let inner_weak = Rc::downgrade(&self.inner);
/// +            let inner_weak = Rc::clone(&self.inner);
/// @@
/// -                    let Some(inner) = inner_weak.upgrade() else {
/// +                    let Some(inner) = Some(Rc::clone(&inner_weak)) else {
/// ```
#[test]
pub(crate) fn hopping_route_dropped_without_dispose_frees_proxy() {
    let (bottom, bottom_handle) = transition("bottom");
    let navigator_handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator_handle.seed_initial(bottom);
    let mut t = Tester::mount(Navigator::new(navigator_handle.clone()));

    let (middle, middle_handle) = transition("middle");
    navigator_handle.push(middle);
    t.pump_for(Duration::ZERO);
    let middle_controller = middle_handle
        .controller()
        .expect("install created the controller");
    // Mid-entrance: a moving train at a value the replacement does not share.
    middle_controller
        .set_value(0.5)
        .expect("no build is running");

    let (top, _top_handle) = transition("top");
    navigator_handle.push_replacement(top);
    t.pump_for(Duration::ZERO);
    assert!(
        bottom_handle.secondary_is_hopping(),
        "the replacement starts at a different value while moving: a hop"
    );

    let proxy = std::rc::Rc::downgrade(&bottom_handle.secondary_animation());
    drop(middle_controller);
    drop(middle_handle);
    drop(bottom_handle);
    t.finish();
    drop(navigator_handle);
    assert!(
        proxy.upgrade().is_none(),
        "the secondary proxy outlived every owner of the route"
    );
}

#[test]
pub(crate) fn replacement_retains_near_zero_secondary_progress_until_crossing() {
    for progress in [0.5e-6, f64::EPSILON / 4.0] {
        let (bottom, bottom_handle) = transition("bottom");
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        navigator.seed_initial(bottom);
        let mut t = Tester::mount(Navigator::new(navigator.clone()));
        let (middle, middle_handle) = transition("middle");
        navigator.push(middle);
        t.pump_for(Duration::ZERO);
        let middle_controller = middle_handle.controller().expect("installed middle");
        middle_controller
            .set_value(progress)
            .expect("no build is running");
        let secondary = bottom_handle.secondary_animation();
        assert_eq!(secondary.value(), progress);

        let (replacement, replacement_handle) = transition("replacement");
        navigator.push_replacement(replacement);
        t.pump_for(Duration::ZERO);
        assert_eq!(
            secondary.value(),
            progress,
            "replacement preserves the previous displayed secondary progress"
        );
        let replacement_controller = replacement_handle
            .controller()
            .expect("installed replacement");
        replacement_controller
            .set_value(progress / 2.0)
            .expect("no build is running");
        assert_eq!(
            secondary.value(),
            progress,
            "the trains have not crossed yet"
        );
        replacement_controller
            .set_value(progress * 2.0)
            .expect("no build is running");
        assert_eq!(
            secondary.value(),
            progress * 2.0,
            "the replacement now drives the secondary"
        );
        // The replaced route may already be disposed: either way it must not
        // drive the output.
        let _ = middle_controller.set_value(0.8);
        assert_eq!(
            secondary.value(),
            progress * 2.0,
            "the old route no longer owns the output"
        );
        t.finish();
    }
}

std::thread_local! {
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static REENTRANT_HANDLE: RefCell<Option<TransitionHandle>> = const { RefCell::new(None) };
}

/// A listener capture whose `Drop` reads the route's controller through the
/// route's handle (parked in a thread-local: the handle is not `Send`).
struct ReadsControllerOnDrop(Arc<AtomicBool>);

impl Drop for ReadsControllerOnDrop {
    fn drop(&mut self) {
        let handle = REENTRANT_HANDLE.with(|slot| slot.borrow_mut().take());
        if let Some(handle) = handle {
            let _ = handle.controller();
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

/// Disposing a route retires its controller's status listeners; a listener
/// capture whose `Drop` reads the controller through the route's handle must
/// not find the route still holding its controller slot. A held slot is a
/// self-deadlock, so the scenario runs on its own thread and the row fails
/// after ten seconds without a completion signal (the stuck thread is leaked).
///
/// Red-check: hold the controller slot's borrow in `TransitionRoute::dispose` while the controller is
/// disposed.
/// ```diff
/// src/navigator/transition_route.rs
///              subscription.detach_with_recovery(&mut recovery.scope());
///          }
/// -        recovery.run(|| drop(outgoing));
/// +        recovery.run(|| {
/// +            let held = self.inner.controller.borrow_mut();
/// +            drop(outgoing);
/// +            drop(held);
/// +        });
/// ```
#[test]
pub(crate) fn dispose_releases_the_controller_slot_before_disposing_it() {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (navigator_handle, mut t) = navigator();
        let (route, animation) = transition("second");
        navigator_handle.push(route);
        complete(&animation);
        t.pump_for(Duration::ZERO);

        let reentered = Arc::new(AtomicBool::new(false));
        let probe = ReadsControllerOnDrop(Arc::clone(&reentered));
        animation
            .controller()
            .expect("install created the controller")
            .listen_status(std::rc::Rc::new(move |_| {
                let _ = &probe;
            }))
            .forget();
        REENTRANT_HANDLE.with(|slot| *slot.borrow_mut() = Some(animation.clone()));

        navigator_handle.pop();
        dismiss(&animation);
        t.pump_for(Duration::ZERO);
        REENTRANT_HANDLE.with(|slot| slot.borrow_mut().take());

        assert_eq!(navigator_handle.route_ids().len(), 1);
        assert!(
            reentered.load(Ordering::SeqCst),
            "disposing the route retired the listener capture"
        );
        let _ = done.send(());
    });
    match finished.recv_timeout(Duration::from_secs(10)) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => {
            panic!("deadlock: dispose held the controller slot while dropping a capture")
        }
        Err(RecvTimeoutError::Disconnected) => panic!("the dispose scenario panicked"),
    }
}
