//! An agent's action reads the tree back once its effect has settled
//! (ADR-0238 §9, R16): a delta against the tree the action started on, the
//! whole tree, or nothing, taken from the frame the action's effect landed in.

use std::rc::Rc;
use std::sync::atomic::AtomicU32;
use std::time::Duration;

use flui_foundation::{ManualClock, RenderId};
use flui_protocol::method;
use flui_protocol::{
    act::ActOutcome, act::EffectKind, input::InputPath, snapshot::ChangedField, snapshot::Snapshot,
    snapshot::SnapshotReading, wire::ActionName,
};
use flui_semantics::{SemanticsAction, SemanticsNode, SemanticsOwner, SemanticsRole};

use super::LeasedWindow;
use flui_view::dev_agent::AgentAnswer;

use super::agent_semantics::{act_params, counter, find, frame, read};
use super::pump_transaction::manual_clock_ui_runtime;
use super::*;

static_assertions::assert_impl_all!(AgentAnswer<ActOutcome>: Send);

fn shown() -> (UiRuntime, Arc<AtomicU32>, LeasedWindow, ScriptedSink) {
    let ui_runtime = UiRuntime::for_test();
    let presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, presses, window, sink)
}

fn tap_and_read(
    ui_runtime: &UiRuntime,
    window: &LeasedWindow,
    snapshot: Snapshot,
) -> AgentAnswer<ActOutcome> {
    let button = find(&read(ui_runtime, window), "Increment").id;
    window
        .call::<method::ElementPerformAction>(
            act_params(window, button, ActionName::Invoke).snapshot(snapshot),
        )
        .expect("the inbox has room")
}

#[test]
fn a_delta_is_read_after_the_frame_the_actions_effect_landed_in() {
    let (ui_runtime, presses, window, mut sink) = shown();
    let mut reply = tap_and_read(&ui_runtime, &window, Snapshot::Delta);

    let _report = ui_runtime.drain_commands();
    assert_eq!(
        presses.load(Ordering::Relaxed),
        1,
        "the handler ran at the drain"
    );
    assert!(
        reply.try_take().is_none(),
        "the reading waits for the frame its effect lands in"
    );
    frame(&ui_runtime, &mut sink);
    let outcome = reply
        .try_take()
        .expect("the frame answered")
        .expect("the action ran");

    assert_eq!(outcome.via, InputPath::Semantic);
    assert_eq!(outcome.effect.kind, EffectKind::Ran);
    assert!(!outcome.readback_failed);
    let Some(SnapshotReading::Delta(delta)) = outcome.snapshot else {
        panic!("a delta was asked for: {:?}", outcome.snapshot);
    };
    assert_eq!(delta.changed.len(), 1, "only the count changed: {delta:?}");
    assert_eq!(delta.changed[0].node.name.as_deref(), Some("Count: 1"));
    assert_eq!(delta.changed[0].changed, vec![ChangedField::Name]);
    assert!(delta.appeared.is_empty() && delta.gone.is_empty());
}

#[test]
fn a_full_reading_is_the_tree_the_frame_left() {
    let (ui_runtime, _presses, window, mut sink) = shown();
    let mut reply = tap_and_read(&ui_runtime, &window, Snapshot::Full);
    let _report = ui_runtime.drain_commands();
    frame(&ui_runtime, &mut sink);

    let outcome = reply
        .try_take()
        .expect("the frame answered")
        .expect("the action ran");
    let Some(SnapshotReading::Full(tree)) = outcome.snapshot else {
        panic!("the whole tree was asked for: {:?}", outcome.snapshot);
    };
    assert_eq!(find(&tree, "Count: 1").name.as_deref(), Some("Count: 1"));
}

#[test]
fn no_reading_answers_at_the_drain() {
    let (ui_runtime, presses, window, _sink) = shown();
    let mut reply = tap_and_read(&ui_runtime, &window, Snapshot::None);
    let _report = ui_runtime.drain_commands();

    let outcome = reply
        .try_take()
        .expect("nothing is owed, so the drain answered")
        .expect("the action ran");
    assert_eq!(outcome.snapshot, None);
    assert!(!outcome.readback_failed);
    assert_eq!(presses.load(Ordering::Relaxed), 1);
}

#[test]
fn an_action_that_dirtied_nothing_still_reads_back_after_a_frame() {
    let ui_runtime = UiRuntime::for_test();
    let render_id = RenderId::new(1);
    let mut node = SemanticsNode::new().with_source_render_id(render_id);
    node.config_mut().set_role(SemanticsRole::Button);
    node.config_mut().set_label("Press");
    node.config_mut().add_action(
        SemanticsAction::Click,
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
    let mut owner = SemanticsOwner::new(Rc::new(|_| {}));
    let root = owner.insert(node);
    owner.set_root(Some(root));
    ui_runtime
        .probe()
        .pipeline()
        .with_mut(|pipeline| pipeline.set_semantics_owner(Some(owner)));
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let element = flui_semantics::element_id_of(render_id);

    ui_runtime
        .presentations
        .primary()
        .agent_frame_asked
        .set(false);
    let mut reply = window
        .call::<method::ElementPerformAction>(
            act_params(&window, element, ActionName::Invoke).snapshot(Snapshot::Delta),
        )
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    assert!(reply.try_take().is_none());
    // The agent's own frame, no work of the application's (ADR-0400 §3).
    assert!(
        ui_runtime.presentations.primary().agent_frame_asked.get(),
        "an action that dirtied nothing still asks for the frame its reading waits on"
    );
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);

    let outcome = reply
        .try_take()
        .expect("a frame with nothing to do still passed")
        .expect("the action ran");
    let Some(SnapshotReading::Delta(delta)) = outcome.snapshot else {
        panic!("a delta was asked for: {:?}", outcome.snapshot);
    };
    assert!(delta.is_empty(), "{delta:?}");
}

#[test]
fn a_window_that_closes_first_leaves_an_outcome_that_ran_without_a_reading() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let render_id = RenderId::new(1);
    let mut node = SemanticsNode::new().with_source_render_id(render_id);
    node.config_mut().set_role(SemanticsRole::Button);
    node.config_mut().set_label("Press");
    node.config_mut().add_action(
        SemanticsAction::Click,
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
    let mut owner = SemanticsOwner::new(Rc::new(|_| {}));
    let root = owner.insert(node);
    owner.set_root(Some(root));
    ui_runtime
        .presentations
        .get(second)
        .expect("the ui_runtime hosts the second presentation")
        .pipeline()
        .with_mut(|pipeline| pipeline.set_semantics_owner(Some(owner)));
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    let element = flui_semantics::element_id_of(render_id);
    let mut reply = window
        .call::<method::ElementPerformAction>(
            act_params(&window, element, ActionName::Invoke).snapshot(Snapshot::Delta),
        )
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    assert!(reply.try_take().is_none(), "the reading is owed");

    assert!(ui_runtime.close_presentation_entered(second));
    let outcome = reply
        .try_take()
        .expect("closing answered what it owed")
        .expect("the action ran before the window closed");
    assert_eq!(outcome.effect.kind, EffectKind::Ran);
    assert!(outcome.readback_failed, "the tree could not be read back");
    assert_eq!(outcome.snapshot, None);
}

/// A lease's end answers the reading an action asked through it still owes, without the
/// reading: the action ran, and the window owes no reading of the lease any more.
///
/// Fails if the end leaves the reading owed, so it is answered at a later frame, after its lease
/// ended.
#[test]
fn a_lease_end_answers_the_reading_its_action_owes_without_it() {
    let (ui_runtime, presses, window, _sink) = shown();
    let mut reply = tap_and_read(&ui_runtime, &window, Snapshot::Delta);
    let _report = ui_runtime.drain_commands();
    assert_eq!(presses.load(Ordering::Relaxed), 1, "the action ran");
    assert!(reply.try_take().is_none(), "the reading waits for a frame");

    let (lease, _window) = window.into_parts();
    lease.end();
    let _report = ui_runtime.drain_commands();
    let outcome = reply
        .try_take()
        .expect("the lease's end answers the reading")
        .expect("the action ran");
    assert!(outcome.readback_failed, "{outcome:?}");
    assert_eq!(outcome.snapshot, None, "{outcome:?}");
    assert!(
        ui_runtime
            .presentations
            .primary()
            .agent_reads
            .borrow()
            .is_empty(),
        "no reading stays owed"
    );
}

/// A window hidden before the frame that takes an action's reading draws none: the action is
/// answered without it a second after it ran, not at once, since the window drew as it ran, and
/// not only at the end of the caller's own timeout.
#[test]
fn a_window_hidden_before_the_reading_answers_the_action_without_it_in_a_second() {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let presses = counter(&ui_runtime, None);
    let id = ui_runtime.presentation_id();
    let window = ui_runtime
        .leased_window(id)
        .expect("the ui_runtime hosts its primary presentation");
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let mut reply = tap_and_read(&ui_runtime, &window, Snapshot::Delta);
    let _report = ui_runtime.drain_commands();
    assert_eq!(presses.load(Ordering::Relaxed), 1, "the action ran");
    ui_runtime.set_presentation_hidden(id, true);

    clock.advance(Duration::from_millis(900));
    let _ = ui_runtime.drain_owner_inbox();
    assert!(reply.try_take().is_none(), "the window may be shown again");
    clock.advance(Duration::from_millis(200));
    let _ = ui_runtime.drain_owner_inbox();
    let outcome = reply
        .try_take()
        .expect("a second is up")
        .expect("the action ran");
    assert!(outcome.readback_failed, "{outcome:?}");
}
