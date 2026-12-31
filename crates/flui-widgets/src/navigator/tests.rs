//! Tests for the route stack.
//!
//! Every test here constructs a `RouteHistory` and nothing else. No element tree,
//! no build owner, no render pipeline, no overlay.

use std::any::Any;
use std::rc::Rc;

use std::cell::RefCell;

use super::binding::RouteBinding;
use super::history::RouteHistory;
use super::pop_scope::PopOutcome;
use super::route::{PushCompletion, Route, RouteId, RouteSettings};

// ============================================================================
// PROBES
// ============================================================================

/// Every lifecycle callback a route received, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Install,
    DidPush,
    DidAdd,
    DidReplace(Option<RouteId>),
    DidPop,
    DidComplete(Option<i32>),
    DidPopNext(RouteId),
    DidChangeNext(Option<RouteId>),
    DidChangePrevious(Option<RouteId>),
    OnPopInvoked(PopOutcome, Option<i32>),
    Dispose,
}

type Log = Rc<RefCell<Vec<Event>>>;

/// A route with an `i32` result and a full callback trace.
struct Probe {
    settings: RouteSettings,
    log: Log,
    /// The `current_result` fallback.
    current_result: Option<i32>,
    /// Whether `did_pop` consents. `false` models `LocalHistoryRoute`.
    consents_to_pop: bool,
    push: PushCompletion,
    finished_when_popped: bool,
    /// The callback that panics once it is recorded.
    panics_in: Option<fn(&Event) -> bool>,
}

impl Probe {
    fn new(log: &Log) -> Self {
        Self {
            settings: RouteSettings::default(),
            log: Rc::clone(log),
            current_result: None,
            consents_to_pop: true,
            push: PushCompletion::Immediate,
            finished_when_popped: true,
            panics_in: None,
        }
    }

    fn record(&self, event: Event) {
        let panics = self.panics_in.is_some_and(|panics_in| panics_in(&event));
        self.log.borrow_mut().push(event);
        assert!(!panics, "the route's own hook");
    }
}

impl Route for Probe {
    type Output = i32;

    fn settings(&self) -> &RouteSettings {
        &self.settings
    }

    fn current_result(&mut self) -> Option<i32> {
        self.current_result
    }

    fn finished_when_popped(&self) -> bool {
        self.finished_when_popped
    }

    fn install(&mut self) {
        self.record(Event::Install);
    }

    fn did_push(&mut self) -> PushCompletion {
        self.record(Event::DidPush);
        self.push.clone()
    }

    fn did_add(&mut self) {
        self.record(Event::DidAdd);
    }

    fn did_replace(&mut self, previous: Option<RouteId>) {
        self.record(Event::DidReplace(previous));
    }

    fn did_pop(&mut self) -> bool {
        self.record(Event::DidPop);
        self.consents_to_pop
    }

    fn did_complete(&mut self, result: Option<&i32>) {
        self.record(Event::DidComplete(result.copied()));
    }

    fn did_pop_next(&mut self, popped: RouteId) {
        self.record(Event::DidPopNext(popped));
    }

    fn did_change_next(&mut self, next: Option<RouteId>) {
        self.record(Event::DidChangeNext(next));
    }

    fn did_change_previous(&mut self, previous: Option<RouteId>) {
        self.record(Event::DidChangePrevious(previous));
    }

    fn on_pop_invoked(&mut self, outcome: PopOutcome, result: Option<&dyn Any>) {
        let result = result
            .and_then(|value| value.downcast_ref::<i32>())
            .copied();
        self.record(Event::OnPopInvoked(outcome, result));
    }

    fn dispose(&mut self) {
        self.record(Event::Dispose);
    }
}

/// An erased pop result, as `RouteHistory::pop` takes one.
fn boxed(value: i32) -> super::route::AnyResult {
    super::route::AnyResult::new(value)
}

// ============================================================================
// 1. LIFECYCLE ORDER
// ============================================================================

// ============================================================================
// 2-3. PUSH / OBSERVER ADDITIONS
// ============================================================================

// ============================================================================
// 3-5. RESULT CHANNEL
// ============================================================================

/// The completer fires exactly once: a route the history has disposed of is
/// not found again.
///
/// Red-check: have `remove_route` answer `true` for a route it does not hold.
/// ```diff
/// src/navigator/history.rs
///  let Some(index) = self.entries.iter().position(|entry| entry.id() == id) else {
///      self.record_undelivered(result);
/// -    return false;
/// +    return true;
/// ```
fn double_pop_or_double_remove_does_not_double_complete() {
    let log: Log = Log::default();
    let mut history = RouteHistory::new();
    let (_bottom, _r0) = history.add_initial(Probe::new(&log));
    let (top, result) = history.push(Probe::new(&log));

    history.remove_route(top, Some(boxed(1)));
    // The navigator applies the outcome; the results complete with it.
    drop(history.take_outcome());
    assert_eq!(result.try_take(), Some(Some(1)));

    // The entry is gone; a second removal finds nothing.
    assert!(!history.remove_route(top, Some(boxed(2))));
    assert_eq!(result.try_take(), None, "the future resolved exactly once");

    let completes = log
        .borrow_mut()
        .iter()
        .filter(|event| matches!(event, Event::DidComplete(_)))
        .count();
    assert_eq!(completes, 1);
}

// ============================================================================
// 6. DELETIONS ARE FIFO
// ============================================================================

// ============================================================================
// 7. NEIGHBOUR ANNOUNCEMENTS
// ============================================================================

// ============================================================================
// 8. DISPOSAL TIMING
// ============================================================================

// ============================================================================
// PUSHING / RouteCommand::PushCompleted
// ============================================================================

// ============================================================================
// 10. RE-ENTRANCY
// ============================================================================

/// A **directly recursive** `flush` is still forbidden and still loud.
/// This is framework misuse, so `PANIC-POLICY`
/// permits the panic.
///
/// The route-binding command queue did **not** relax this. What changed is that
/// route callbacks no longer reach `flush` at all: `RouteBinding` enqueues a
/// `RouteCommand`, and the running flush drains it (see
/// `route_binding_finalize_during_flush_is_deferred`). So this assert now guards
/// only a genuine recursive call, and it is still tested directly — a `Route`
/// hook receives `&mut self` and cannot reach the history, exactly as the route
/// stack enforces.
///
/// Red-check: delete the `assert!` in `RouteHistory::flush`.
/// ```diff
/// src/navigator/history.rs
///  assert!(
/// -    !self.flushing.get(),
/// +    true,
/// ```
fn reentrant_flush_panics_with_bug() {
    let mut history = RouteHistory::new();
    history.force_flushing_for_test();
    let refused = flui_foundation::panic::catch(|| history.flush(true))
        .expect_err("a re-entered flush must panic");
    let message = refused
        .payload()
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| refused.payload().downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(
        message.contains("BUG: flush_history_updates re-entered"),
        "reentrant_flush_panics_with_bug: unexpected diagnostic {message:?}"
    );
}

// ============================================================================
// 12. THE ROUTE-ANIMATION SEAM
// ============================================================================

/// A route that raises a `RouteCommand` from one of its lifecycle callbacks —
/// the shape of a zero-duration `TransitionRoute`.
///
/// `did_push` no longer has any seam of its own to raise `PushCompleted`
/// through — that command is now raised only by the continuation
/// `NavigatorShared::apply` registers on the future `did_push` hands out
/// (ADR-0064), never by a route calling back into its own binding. So an
/// `Animating` push here — zero-duration or not — parks in `Pushing` until
/// the test raises `PushCompleted` itself, standing in for that continuation.
struct SeamRoute {
    settings: RouteSettings,
    binding: Option<RouteBinding>,
    /// Raised from `did_pop`, i.e. inside the flush that pops it.
    finalize_on_pop: bool,
    push: PushCompletion,
    finished_when_popped: bool,
}

impl SeamRoute {
    fn new() -> Self {
        Self {
            settings: RouteSettings::default(),
            binding: None,
            finalize_on_pop: false,
            push: PushCompletion::Immediate,
            finished_when_popped: true,
        }
    }

    /// An exit transition that finishes synchronously inside `did_pop`.
    fn finalizing_on_pop(mut self) -> Self {
        self.finalize_on_pop = true;
        self.finished_when_popped = false;
        self
    }
}

impl Route for SeamRoute {
    type Output = i32;

    fn settings(&self) -> &RouteSettings {
        &self.settings
    }

    fn finished_when_popped(&self) -> bool {
        self.finished_when_popped
    }

    fn did_push(&mut self) -> PushCompletion {
        self.push.clone()
    }

    fn did_pop(&mut self) -> bool {
        if self.finalize_on_pop
            && let Some(binding) = &self.binding
        {
            binding.finalize();
        }
        true
    }
}

/// Drive a history's command queue without a navigator: the test's stand-in for
/// `NavigatorShared::pump_route_commands`'s `wake`.
///
/// Deliberately a **no-op**: the whole point of the command queue is that a command raised
/// during a flush is drained by that flush, so `wake` has nothing to do. Commands
/// raised *outside* a flush are applied by the explicit `flush` the test drives.
fn inert_wake() -> Rc<dyn Fn()> {
    Rc::new(|| {})
}

fn binding_for(
    history: &RouteHistory,
    id: RouteId,
) -> (
    RouteBinding,
    Rc<super::binding::RouteRegistries>,
    super::binding::RouteVsync,
) {
    let registries = Rc::new(super::binding::RouteRegistries::new());
    let vsync = Rc::new(std::cell::RefCell::new(None));
    let binding = RouteBinding::new(
        id,
        history.command_queue(),
        inert_wake(),
        Rc::clone(&vsync),
        Rc::clone(&registries),
    );
    (binding, registries, vsync)
}

/// A route raising `finalize()` from `did_pop` — i.e. **inside** the flush that
/// pops it — must not re-enter `flush`. The binding enqueues a
/// `RouteCommand` and the running flush drains it, costing one extra pass.
///
/// Before the command queue existed this shape was structurally unreachable. It is the reason the
/// `BUG:` assert existed.
///
/// Red-check: leave a command raised during the walk to a later flush.
/// ```diff
/// src/navigator/history.rs
/// -        while self.apply_pending_commands() {
/// +        while false {
/// ```
fn route_binding_finalize_during_flush_is_deferred_not_reentrant() {
    let log: Log = Log::default();
    let mut history = RouteHistory::new();
    history.add_initial(Probe::new(&log));

    let id = RouteId::next();
    let mut route = SeamRoute::new().finalizing_on_pop();
    let (binding, _registries, _vsync) = binding_for(&history, id);
    route.binding = Some(binding);
    let (top, result) = history.push_with_id(id, route);
    assert_eq!(history.len(), 2);

    // `did_pop` raises `finalize()` mid-flush. No panic, no hang.
    assert!(history.pop(Some(boxed(5))));
    // The navigator applies the outcome; the results complete with it.
    drop(history.take_outcome());

    assert_eq!(
        history.state_of(top),
        None,
        "the finalized route was disposed and dropped"
    );
    assert_eq!(history.len(), 1);
    assert_eq!(result.try_take(), Some(Some(5)), "and it still completed");
    assert_eq!(
        history.last_flush_passes(),
        2,
        "one walk, then one settling pass for the deferred command"
    );
    assert!(!history.has_pending_commands());
}

// ============================================================================
// 10. A HOOK THAT PANICS
// ============================================================================

/// The value a route was popped with reaches whoever awaits it although another
/// hook of that flush panics: the unwind, which holds the history's borrow,
/// completes nothing, and the next flush owes it still. A route whose own
/// `did_pop` panics has no value to give, and its result ends with it.
fn a_flush_a_hook_cut_still_owes_the_popped_value() {
    let cuts: [fn(&Event) -> bool; 2] = [
        |event| matches!(event, Event::DidPopNext(_)),
        |event| matches!(event, Event::OnPopInvoked(..)),
    ];
    for cut in cuts {
        let log: Log = Log::default();
        let mut history = RouteHistory::new();
        for _ in 0..2 {
            let mut probe = Probe::new(&log);
            probe.panics_in = Some(cut);
            history.add_initial(probe);
        }
        let mut top = Probe::new(&log);
        top.panics_in = Some(cut);
        let (_, result) = history.push(top);
        drop(history.take_outcome());
        let popped = std::panic::AssertUnwindSafe(|| history.pop(Some(boxed(5))));
        assert!(
            flui_foundation::panic::catch(popped).is_err(),
            "the hook panics"
        );
        assert_eq!(result.try_take(), None, "nothing completes in the unwind");
        history.flush(false);
        assert_eq!(result.try_take(), None, "nor under the history's borrow");
        drop(history.take_outcome());
        assert_eq!(result.try_take(), Some(Some(5)));
        assert!(
            log.borrow()
                .contains(&Event::OnPopInvoked(PopOutcome::Popped, Some(5))),
            "the route's hook reads the value"
        );
    }

    let log: Log = Log::default();
    let mut history = RouteHistory::new();
    history.add_initial(Probe::new(&log));
    let mut top = Probe::new(&log);
    top.panics_in = Some(|event| matches!(event, Event::DidPop));
    let (_, result) = history.push(top);
    let popped = std::panic::AssertUnwindSafe(|| history.pop(Some(boxed(5))));
    assert!(
        flui_foundation::panic::catch(popped).is_err(),
        "the hook panics"
    );
    drop(history);
    assert_eq!(result.try_take(), Some(None), "it ends with its route");
}

/// A refused pop reaches the hook of the route on top, with the value lent.
fn a_refused_pop_reaches_the_routes_hook() {
    let log: Log = Log::default();
    let mut history = RouteHistory::new();
    history.add_initial(Probe::new(&log));
    log.borrow_mut().clear();
    history.notify_pop_refused(Some(boxed(5).as_any()));
    assert_eq!(
        *log.borrow(),
        [Event::OnPopInvoked(PopOutcome::Refused, Some(5))]
    );
    drop(history.take_outcome());
}

// ============================================================================
// 11. PURITY
// ============================================================================

/// History failure paths: identity exhaustion, terminal bindings, double completion,
/// re-entered flush and deferred finalization. Each row runs to completion and a failing row
/// is named.
#[test]
fn history_reentrancy_and_completion_contracts() {
    let rows: [(&str, fn()); 7] = [
        (
            "a_flush_a_hook_cut_still_owes_the_popped_value",
            a_flush_a_hook_cut_still_owes_the_popped_value,
        ),
        (
            "a_refused_pop_reaches_the_routes_hook",
            a_refused_pop_reaches_the_routes_hook,
        ),
        (
            "route_identity_exhaustion_preserves_history_authority",
            super::route::route_identity_exhaustion_preserves_history_authority,
        ),
        (
            "terminal_binding_authority_is_closed_before_route_retirement",
            super::navigator::terminal_binding_authority_is_closed_before_route_retirement,
        ),
        (
            "double_pop_or_double_remove_does_not_double_complete",
            double_pop_or_double_remove_does_not_double_complete,
        ),
        (
            "reentrant_flush_panics_with_bug",
            reentrant_flush_panics_with_bug,
        ),
        (
            "route_binding_finalize_during_flush_is_deferred_not_reentrant",
            route_binding_finalize_during_flush_is_deferred_not_reentrant,
        ),
    ];
    let mut failures = Vec::new();
    for (name, row) in rows {
        if flui_foundation::panic::catch(row).is_err() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "history rows failed: {failures:?}");
}
