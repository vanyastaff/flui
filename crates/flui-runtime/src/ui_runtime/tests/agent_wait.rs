//! An agent's waits (ADR-0238 §7, R18): a condition the owner holds out for without polling,
//! answered at the frame that makes it hold or at its deadline, refused past the window's cap,
//! and answered `gone` when the window closes first.

use std::time::Duration;

use flui_foundation::{ManualClock, MonotonicClock as _};
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::{EventTime, PlatformInput};
use flui_protocol::method;
use flui_protocol::{
    error::ErrorCode,
    error::HandleKind,
    error::Retry,
    events::EventFilter,
    events::EventName,
    input::{InputCount, InputKind, TapParams},
    locator::{Locator, Target},
    tree::{ElementRef, WindowId},
    wait::{ClearedBy, Condition, SettleScope, UnsettledReason, WaitEnd, WaitOutcome, WaitParams},
    wire::ActionName,
};

use super::LeasedWindow;
use flui_view::dev_agent::AgentAnswer;

use super::agent_semantics::{act_params, counter, find, frame, read};
use super::pump_transaction::manual_clock_ui_runtime;
use super::*;

static_assertions::assert_impl_all!(AgentAnswer<WaitOutcome>: Send);

fn window_id(ui_runtime: &UiRuntime) -> WindowId {
    WindowId::from_u64(ui_runtime.presentation_id().as_u64())
        .expect("a presentation id packs a non-zero generation")
}

/// A counter on a manual clock, one frame in, and the agent that waits on it.
fn shown() -> (UiRuntime, ManualClock, LeasedWindow, ScriptedSink) {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, clock, window, sink)
}

fn wait(
    ui_runtime: &UiRuntime,
    window: &LeasedWindow,
    condition: Condition,
    timeout_ms: Option<u64>,
) -> AgentAnswer<WaitOutcome> {
    let mut params = WaitParams::new(window_id(ui_runtime), condition);
    params.timeout_ms = timeout_ms;
    window
        .call::<method::WaitUntil>(params)
        .expect("the inbox has room")
}

fn appears(name: &str) -> Condition {
    Condition::Appears(Locator::named(name))
}

#[test]
fn a_wait_is_satisfied_at_the_frame_its_condition_first_holds() {
    let (ui_runtime, _clock, window, mut sink) = shown();
    let mut reply = wait(&ui_runtime, &window, appears("Count: 1"), None);
    let _report = ui_runtime.drain_commands();
    assert!(
        reply.try_take().is_none(),
        "the condition does not hold yet, so the wait is parked"
    );

    let button = find(&read(&ui_runtime, &window), "Increment").id;
    let tap = window
        .call::<method::ElementPerformAction>(act_params(&window, button, ActionName::Invoke))
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    drop(tap);
    assert!(
        reply.try_take().is_none(),
        "the tap changed the app, but the tree the wait sees is the committed one"
    );

    frame(&ui_runtime, &mut sink);
    let outcome = reply
        .try_take()
        .expect("the frame that committed the new count answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.frames, 1);
    let names: Vec<_> = outcome
        .observation
        .matched
        .iter()
        .filter_map(|node| node.name.as_deref())
        .collect();
    assert_eq!(names, ["Count: 1"]);
}

#[test]
fn a_condition_that_holds_already_answers_at_the_drain() {
    let (ui_runtime, _clock, window, _sink) = shown();
    let mut reply = wait(&ui_runtime, &window, appears("Increment"), None);
    let _report = ui_runtime.drain_commands();

    let outcome = reply
        .try_take()
        .expect("nothing to wait for")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.frames, 0);
}

#[test]
fn a_frame_count_keeps_frames_coming_and_counts_the_ones_after_the_request() {
    let (ui_runtime, _clock, window, mut sink) = shown();
    let mut reply = wait(&ui_runtime, &window, Condition::Frames(2), None);
    let _report = ui_runtime.drain_commands();
    assert!(reply.try_take().is_none());
    assert!(
        ui_runtime.needs_redraw(),
        "an idle window would never present the frames the wait counts"
    );

    frame(&ui_runtime, &mut sink);
    assert!(reply.try_take().is_none(), "one frame of two");
    assert!(
        ui_runtime.needs_redraw(),
        "the wait asks for the next frame itself"
    );
    frame(&ui_runtime, &mut sink);
    let outcome = reply
        .try_take()
        .expect("the second frame answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.frames, 2);
}

#[test]
fn a_wait_that_runs_out_answers_unsatisfied_at_its_deadline_without_a_frame() {
    let (ui_runtime, clock, window, _sink) = shown();
    assert_eq!(ui_runtime.next_wake(), None, "a still window has no wake");
    let mut reply = wait(&ui_runtime, &window, appears("Missing"), Some(50));
    let _report = ui_runtime.drain_commands();
    assert!(reply.try_take().is_none());
    assert_eq!(
        ui_runtime.next_wake(),
        Some(clock.now() + Duration::from_millis(50)),
        "the deadline is a wake, so a window that draws nothing still times out"
    );

    clock.advance(Duration::from_millis(30));
    let _ = ui_runtime.drain_owner_inbox();
    assert!(reply.try_take().is_none(), "20 ms are left");

    clock.advance(Duration::from_millis(30));
    let _ = ui_runtime.drain_owner_inbox();
    let outcome = reply
        .try_take()
        .expect("the wake at the deadline answered")
        .expect("running out is an answer, not an error");
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
    assert_eq!(outcome.frames, 0);
    assert_eq!(outcome.observation.count, 0);
    assert_eq!(
        ui_runtime.next_wake(),
        None,
        "an answered wait leaves no wake behind"
    );
}

#[test]
fn a_timeout_names_why_the_window_had_not_settled() {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    // No frame has run: the attach asked for one.
    let mut reply = wait(
        &ui_runtime,
        &window,
        Condition::All(vec![Condition::Settled, appears("Missing")]),
        Some(0),
    );
    let _ = ui_runtime.drain_owner_inbox();

    let outcome = reply
        .try_take()
        .expect("a zero timeout is up at the end of the turn that parked it")
        .expect("running out is an answer");
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
    assert_eq!(
        outcome.scope,
        SettleScope::RuntimeOnly,
        "a runtime whose host composes no half answers from its own"
    );
    let reasons: Vec<_> = outcome.unsettled.iter().map(|cause| cause.reason).collect();
    assert!(
        reasons.contains(&UnsettledReason::NeedsRedraw),
        "a frame was still wanted: {reasons:?}"
    );
    for cause in &outcome.unsettled {
        assert_eq!(
            cause.cleared_by,
            if cause.reason == UnsettledReason::Timer {
                ClearedBy::Deadline
            } else {
                ClearedBy::NextFrame
            },
            "a redraw, a scheduled frame and queued work are the next turn's, a timer its \
             deadline's: {cause:?}"
        );
    }
}

#[test]
fn a_parked_wait_is_not_a_reason_the_window_has_not_settled() {
    let (ui_runtime, _clock, window, _sink) = shown();
    let now = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is hosted")
        .clock()
        .now();
    let gathered = || {
        let mut unsettled_causes = crate::settledness::UnsettledCauses::new(now);
        ui_runtime.unsettled(&mut unsettled_causes);
        unsettled_causes
    };
    let before = gathered();

    let _parked = wait(&ui_runtime, &window, appears("Missing"), Some(10));
    let _report = ui_runtime.drain_commands();

    let after = gathered();
    assert_eq!(
        after.next_deadline(),
        Some(now + Duration::from_millis(10)),
        "the parked wait's deadline is the earliest wake"
    );
    assert_eq!(
        after.causes().collect::<Vec<_>>(),
        before.causes().collect::<Vec<_>>(),
        "what a wait itself holds out for is not why the window is busy"
    );
}

#[test]
fn a_window_admits_a_bounded_number_of_waits_and_refuses_the_next_with_a_typed_error() {
    let (ui_runtime, _clock, window, _sink) = shown();
    // The inbox holds 256 commands, so the waits go in two waves.
    let mut parked = Vec::new();
    for _ in 0..2 {
        parked.extend((0..128).map(|_| wait(&ui_runtime, &window, appears("Missing"), None)));
        let _report = ui_runtime.drain_commands();
    }
    let mut refused = wait(&ui_runtime, &window, appears("Missing"), None);
    let _report = ui_runtime.drain_commands();

    let error = refused
        .try_take()
        .expect("the wait past the cap is answered at once")
        .expect_err("it is refused, not parked or taking an older one's place");
    assert!(
        error.message.contains("as many waits"),
        "busy because the cap is reached: {}",
        error.message
    );
    assert_eq!(error.code, ErrorCode::Busy);
    assert_eq!(error.retry, Retry::Soon);
    assert!(
        parked.iter_mut().all(|reply| reply.try_take().is_none()),
        "the waits already admitted are untouched"
    );
}

#[test]
fn a_wait_nobody_takes_any_more_gives_up_its_place() {
    let (ui_runtime, _clock, window, _sink) = shown();
    let mut parked = Vec::new();
    for _ in 0..2 {
        parked.extend((0..128).map(|_| wait(&ui_runtime, &window, appears("Missing"), None)));
        let _report = ui_runtime.drain_commands();
    }
    // Every asker goes away, as a driver's connection does mid-wait.
    drop(parked);
    let mut admitted = wait(&ui_runtime, &window, appears("Missing"), None);
    let _report = ui_runtime.drain_commands();
    assert!(
        admitted.try_take().is_none(),
        "the abandoned waits held no place: this one is parked, not refused"
    );
    ui_runtime.evaluate_agent_waits(false);
    let state = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is hosted");
    assert_eq!(
        state.agent_waits.borrow().len(),
        1,
        "only the wait someone takes is still parked"
    );
}

/// A wait the close itself satisfies is: on the window's last event, or on the input that closed
/// it. One for an element is not, though the element went with its window.
#[test]
fn a_wait_ends_satisfied_by_the_close_it_held_out_for() {
    let closed = || Condition::Event(EventFilter::new(EventName::WindowClosed));
    let press = || Condition::Input(InputCount::new(InputKind::KeyDown, 1));
    let rows = [
        (closed(), true),
        (press(), true),
        (Condition::Any(vec![Condition::Frames(5), press()]), true),
        (Condition::All(vec![closed(), press()]), true),
        (Condition::All(vec![closed(), Condition::Settled]), false),
        (Condition::All(vec![closed(), Condition::Frames(5)]), false),
        (Condition::Gone(Locator::default()), false),
        (
            Condition::Input(InputCount::new(InputKind::KeyDown, 2)),
            false,
        ),
    ];
    for (condition, satisfied) in rows {
        let mut ui_runtime = UiRuntime::for_test();
        let second = ui_runtime.install_second_presentation_for_test();
        let window = ui_runtime
            .leased_window(second)
            .expect("the ui_runtime hosts the second presentation");
        let mut reply = window
            .call::<method::WaitUntil>(WaitParams::new(window.id(), condition.clone()))
            .expect("the inbox has room");
        let _report = ui_runtime.drain_commands();
        assert!(reply.try_take().is_none(), "{condition:?} is parked");
        // Keys go to the window that last gained focus.
        ui_runtime.notify_presentation_focus_gained(second);
        let escape = KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::Named(NamedKey::Escape),
            Code::Escape,
            EventTime::from_nanos(1),
        );
        ui_runtime.enter(|ui_runtime| {
            ui_runtime.handle_input_addressed(second, PlatformInput::Keyboard(escape))
        });

        assert!(ui_runtime.close_presentation_entered(second));
        let answer = reply.try_take().expect("closing answered what it held");
        match answer {
            Ok(outcome) => {
                assert!(satisfied, "{condition:?}: {outcome:?}");
                assert_eq!(outcome.end, WaitEnd::Satisfied, "{condition:?}");
            }
            Err(error) => {
                assert!(!satisfied, "{condition:?}: {error:?}");
                assert_eq!(error.code, ErrorCode::Gone, "{condition:?}");
            }
        }
    }
}

#[test]
fn a_window_that_closes_first_answers_its_waits_gone() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    let mut reply = window
        .call::<method::WaitUntil>(WaitParams::new(window.id(), Condition::Frames(5)))
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    assert!(reply.try_take().is_none(), "the wait is parked");

    assert!(ui_runtime.close_presentation_entered(second));
    let error = reply
        .try_take()
        .expect("closing answered what it held")
        .expect_err("the window is gone");
    assert_eq!(
        (error.code, error.kind, error.handle.as_deref()),
        (
            ErrorCode::Gone,
            Some(HandleKind::Window),
            Some(window.id().to_string().as_str())
        )
    );
}

#[test]
fn a_timer_the_window_waits_on_is_named_with_when_it_is_due() {
    // A window that fails its gesture-geometry query is asked again at a time of its own: a
    // runtime that waits for it is not settled.
    let failing = Rc::new(
        flui_platform::testing::MockWindow::new().with_gesture_geometry(Err(
            flui_platform::PreferenceQueryError::failed(
                "the test's window has no answer".to_owned(),
            ),
        )),
    );
    let clock = flui_scheduler::ClockSource::Manual(ManualClock::new());
    let ui_runtime = UiRuntime::for_test_on(Rc::clone(&failing) as Rc<_>, clock);
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let mut reply = wait(&ui_runtime, &window, Condition::Settled, Some(0));
    let _ = ui_runtime.drain_owner_inbox();

    let outcome = reply
        .try_take()
        .expect("a zero timeout is up at the end of the turn that parked it")
        .expect("running out is an answer");
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
    let timer = outcome
        .unsettled
        .iter()
        .find(|cause| cause.reason == UnsettledReason::Timer)
        .unwrap_or_else(|| panic!("a timer is pending: {:?}", outcome.unsettled));
    assert!(
        timer.due_in_ms.is_some(),
        "when it is due is part of the cause: {timer:?}"
    );
    assert_eq!(
        timer.cleared_by,
        ClearedBy::Deadline,
        "a turn at its deadline discharges a timer: {timer:?}"
    );
}

/// Puts two nodes under one identity in the primary window's tree, which nothing can publish or
/// read, until its next frame assembles the tree again.
fn break_tree(ui_runtime: &UiRuntime) {
    let mut owner = flui_semantics::SemanticsOwner::new(Rc::new(|_| {}));
    let mut insert = |place: usize| {
        let authored = flui_foundation::RenderId::new(place);
        owner.insert(flui_semantics::SemanticsNode::new().with_source_render_id(authored))
    };
    let (root, one, twin) = (insert(1), insert(2), insert(2));
    owner.add_child(root, one);
    owner.add_child(root, twin);
    owner.set_root(Some(root));
    let state = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is hosted");
    state
        .pipeline()
        .with_mut(|pipeline| pipeline.set_semantics_owner(Some(owner)));
}

#[test]
fn a_wait_outlasts_a_tree_that_cannot_be_read_and_names_it_at_its_deadline() {
    let (ui_runtime, clock, window, mut sink) = shown();
    break_tree(&ui_runtime);
    let mut patient = wait(&ui_runtime, &window, appears("Increment"), Some(5000));
    let mut brief = wait(&ui_runtime, &window, appears("Increment"), Some(50));
    let _report = ui_runtime.drain_commands();
    assert!(patient.try_take().is_none() && brief.try_take().is_none());

    clock.advance(Duration::from_millis(60));
    let _ = ui_runtime.drain_owner_inbox();
    let error = brief
        .try_take()
        .expect("the wake at the deadline answered")
        .expect_err("a tree nobody can read is no \"not yet\"");
    assert_eq!(error.code, ErrorCode::Platform);
    assert!(error.message.contains("malformed"), "{}", error.message);
    assert!(patient.try_take().is_none(), "a frame may mend the tree");

    frame(&ui_runtime, &mut sink);
    let outcome = patient
        .try_take()
        .expect("the frame that mended the tree answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
}

#[test]
fn a_lease_that_ends_leaves_no_copy_of_an_idle_windows_tree() {
    let (ui_runtime, _clock, window, _sink) = shown();
    let _ = read(&ui_runtime, &window);
    let keeps = || {
        let state = ui_runtime
            .presentations
            .get(ui_runtime.presentation_id())
            .expect("the primary presentation is hosted");
        state.pipeline().with(|pipeline| {
            let owner = pipeline.semantics_owner();
            owner.expect("the window drew").keeps_agent_tree()
        })
    };
    assert!(keeps(), "the next read of the agent finds it");
    drop(window);
    let _report = ui_runtime.drain_commands();
    assert!(!keeps());
}

/// A tap whose target cannot be looked up, for the frame that shows two nodes under one identity,
/// holds on as a wait does, and lands after the frame that mends the tree. In a window that draws
/// no such frame it is answered at its deadline, with the tree as the reason.
#[test]
fn a_tap_outlasts_a_tree_that_cannot_be_read() {
    let (ui_runtime, clock, window, mut sink) = shown();
    let id = ui_runtime.presentation_id();
    let handle = find(&read(&ui_runtime, &window), "Increment").id;
    let handle = ElementRef::new(window.id(), handle);
    for target in [Locator::named("Increment").into(), handle.into()] {
        break_tree(&ui_runtime);
        ui_runtime.set_presentation_hidden(id, true);
        let tap = |timeout_ms| {
            let mut params = TapParams::new(Target::clone(&target));
            params.options.timeout_ms = Some(timeout_ms);
            let asked = window.call::<method::ElementTap>(params);
            asked.expect("the inbox has room")
        };
        let (mut patient, mut brief) = (tap(5000), tap(50));
        let _report = ui_runtime.drain_commands();
        assert!(patient.try_take().is_none() && brief.try_take().is_none());

        clock.advance(Duration::from_millis(60));
        let _ = ui_runtime.drain_owner_inbox();
        let error = brief
            .try_take()
            .expect("the wake at the deadline answered")
            .expect_err("nothing was tapped");
        assert!(error.message.contains("malformed"), "{}", error.message);

        ui_runtime.set_presentation_hidden(id, false);
        let landed = (0..20).find_map(|_| {
            clock.advance(Duration::from_millis(16));
            let now = clock.now();
            let _ = ui_runtime.enter(|ui_runtime| {
                ui_runtime.drive_frame(now, || {}, || ui_runtime.render_frame(&mut sink))
            });
            patient.try_take()
        });
        let landed = landed.expect("a frame after the one that mended the tree answered");
        landed.expect("the tap ran");
    }
}
