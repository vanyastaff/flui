//! [`Actions`] resolution against a mounted tree, driven the way an action is
//! invoked: a key the focused subtree ignored reaches a `Shortcuts`, which
//! maps it to an intent and invokes the nearest enabled action with the key
//! event's `EventContext`. The nearest enabled action wins, a disabled one stops
//! resolution at its own scope, and a lookup with no binding leaves the key
//! unconsumed.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_interaction::events::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_view::prelude::*;
use flui_widgets::SizedBox;
use flui_widgets::{Actions, CallbackAction, Focus, Intent, Shortcuts, SingleActivator};

use crate::common::harness::{Harness, mount};
use crate::common::{ProbeSignals, SignalProbe};

struct AddToCounter(usize);
impl Intent for AddToCounter {}

/// Ctrl+A, the key every test here binds to `AddToCounter`.
fn ctrl_a() -> KeyEvent {
    KeyEventBuilder::new(Code::Unidentified)
        .state(KeyState::Down(KeyPress::First))
        .key(Key::character("a"))
        .modifiers(Modifiers::CONTROL)
        .build()
}

/// A focusable leaf under a `Shortcuts` that maps Ctrl+A to
/// `AddToCounter(amount)`. Whatever `Actions` wrap it resolve the intent.
fn invoker(amount: usize, field: &Rc<FocusNode>) -> Shortcuts {
    Shortcuts::new(Focus::new(SizedBox::new(1.0, 1.0)).focus_node(Rc::clone(field))).shortcut(
        SingleActivator::character("a").control(),
        AddToCounter(amount),
    )
}

/// Focus `field` and press Ctrl+A. Returns whether the key was consumed —
/// `true` only when an enabled action ran.
fn press(harness: &Harness, field: &Rc<FocusNode>) -> bool {
    let _ = field.request_focus();
    harness
        .focus_manager()
        .dispatch_key_event(&ctrl_a())
        .is_handled()
}

/// Nearest-scope-first with the typed payload delivered: the inner
/// binding shadows the outer, and the intent's field reaches the closure.
///
/// Red-check: where a chain encloses the scope, provide it without the scope's
/// own bindings; the outer counter moves and the inner assertion flips.
///
/// FLUI has one dispatch path (no replaceable `ActionDispatcher`, ADR-0023
/// deferred).
/// ```diff
/// src/interaction/actions.rs
/// -        values.value(EnclosingActions(layered_chain(
/// -            EnclosingActions::depend_on(ctx),
/// -            Rc::clone(&self.own),
/// -        )));
/// +        let own = Rc::clone(&self.own);
/// +        values.value(EnclosingActions(
/// +            EnclosingActions::depend_on(ctx).unwrap_or_else(|| layered_chain(None, own)),
/// +        ));
/// ```
pub(crate) fn the_nearest_enabled_action_wins_and_receives_the_payload() {
    let outer_sum = Arc::new(AtomicUsize::new(0));
    let inner_sum = Arc::new(AtomicUsize::new(0));
    let field = FocusNode::with_debug_label("nearest-field");

    let outer_counter = Arc::clone(&outer_sum);
    let inner_counter = Arc::clone(&inner_sum);
    let harness = mount(
        Actions::new(Actions::new(invoker(5, &field)).action(CallbackAction::new(
            move |_ctx, intent: &AddToCounter| {
                inner_counter.fetch_add(intent.0, Ordering::SeqCst);
            },
        )))
        .action(CallbackAction::new(move |_ctx, intent: &AddToCounter| {
            outer_counter.fetch_add(intent.0, Ordering::SeqCst);
        })),
    );

    assert!(
        press(&harness, &field),
        "an enabled action consumed the key"
    );
    assert_eq!(
        inner_sum.load(Ordering::SeqCst),
        5,
        "the nearest action ran, payload intact"
    );
    assert_eq!(
        outer_sum.load(Ordering::SeqCst),
        0,
        "the outer action was shadowed"
    );
}

/// A `CallbackAction` runs inside the key event's dispatch: it writes a
/// signal through the `ctx` it receives, and the signal's reader rebuilds.
pub(crate) fn callback_action_writes_through_the_key_events_ctx() {
    let field = FocusNode::with_debug_label("writing-field");
    let probe_field = Rc::clone(&field);
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        Actions::new(invoker(3, &probe_field)).action(CallbackAction::new(
            move |ctx, intent: &AddToCounter| count.update(ctx, |n| *n += intent.0 as u32),
        ))
    });
    let mut harness = mount(probe.view());

    assert!(press(&harness, &field), "the action consumed the key");
    assert_eq!(probe.value(), Ok(3), "the write landed at dispatch");
    harness.tick();
    assert_eq!(probe.reads(), [0, 3], "and the reader rebuilt once");
}

/// A refused write inside an action is reported at the dispatch boundary,
/// not panicked, and the action still counts as performed.
pub(crate) fn a_refused_write_in_a_callback_action_is_reported_not_panicked() {
    let field = FocusNode::with_debug_label("refused-field");
    let probe_field = Rc::clone(&field);
    let probe = SignalProbe::new(move |ProbeSignals { released, .. }| {
        Actions::new(invoker(1, &probe_field)).action(CallbackAction::new(
            move |ctx, _: &AddToCounter| released.set(ctx, 1),
        ))
    });
    let mut harness = mount(probe.view());

    let (consumed, log) = flui_testing::log_capture::capture(|| press(&harness, &field));

    assert!(consumed, "the action ran and consumed the key");
    assert!(
        log.contains("an event callback's signal write was refused"),
        "the refusal is logged at the dispatch boundary: {log}"
    );
    harness.tick();
    assert_eq!(probe.value(), Ok(0), "other state is intact");
}

/// An `Actions` over another that is built again alone, with what is under it the same view, answers
/// with what it binds now.
///
/// Red-check: read the enclosing chain in `Actions::provide` with no dependency on it.
/// ```diff
/// src/interaction/actions.rs
/// -            EnclosingActions::depend_on(ctx),
/// +            ctx.get::<EnclosingActions, _>(|enclosing| enclosing.0.clone()),
/// ```
#[test]
fn an_inner_scope_follows_the_bindings_of_one_above_built_again_alone() {
    struct Unbound;
    impl Intent for Unbound {}

    let field = FocusNode::with_debug_label("under-two-scopes");
    let inner = Actions::new(invoker(1, &field))
        .action(CallbackAction::new(|_, _: &Unbound| {}))
        .into_view()
        .boxed();
    let answered = Rc::new(Cell::new(0));
    let by_build = Rc::clone(&answered);
    let build = Cell::new(0);
    let signal = Rc::new(Cell::new(None));
    let caught = Rc::clone(&signal);
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        caught.set(Some(count));
        build.set(build.get() + 1);
        let (build, answered) = (build.get(), Rc::clone(&by_build));
        Actions::new(inner.clone()).action(CallbackAction::new(move |_, _: &AddToCounter| {
            answered.set(build);
        }))
    });
    let mut harness = mount(probe.view());
    assert!(press(&harness, &field));
    assert_eq!(answered.get(), 1);

    let count = signal.get().expect("the probe built");
    let written = probe.write(|ctx| count.update(ctx, |n| *n += 1));
    assert_eq!(written, Ok(()));
    harness.tick();
    assert!(press(&harness, &field));
    assert_eq!(answered.get(), 2, "the binding of the last build");
}

/// A closure that answers that it did not do it leaves its key unconsumed, for the platform; one that says nothing
/// about it, or that it did, has taken it.
#[test]
fn a_callback_action_that_did_nothing_leaves_its_key_unconsumed() {
    use flui_widgets::ActionOutcome;

    for did in [ActionOutcome::Performed, ActionOutcome::NotPerformed] {
        let field = FocusNode::with_debug_label("answering-field");
        let harness = mount(
            Actions::new(invoker(1, &field))
                .action(CallbackAction::new(move |_, _: &AddToCounter| did)),
        );
        assert_eq!(press(&harness, &field), did == ActionOutcome::Performed);
    }
}
