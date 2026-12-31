//! An agent's event streams (ADR-0238 §2, ADR-0421 §1): what a window emits to the streams of
//! the leases whose subscriptions select it and to the waits parked on it, the bound on each
//! stream, the caps on subscriptions, and the end of every stream when the window closes.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_foundation::trail::{Ran, Trail};
use flui_foundation::{FrameEpoch, GpuFault, ManualClock, PresentationAddress};
use flui_interaction::events::{
    Code, PointerEvent, PointerKind, PointerSignal, PointerSource, make_down_event_for_id,
    make_up_event_for_id,
};
use flui_interaction::ids::PointerId;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_platform::{EventTime, PlatformInput, PointerFrame};
use flui_protocol::act::JournalSpan;
use flui_protocol::method;
use flui_protocol::{
    error::ErrorCode, error::ErrorObject, error::Retry, events::Event, events::EventFilter,
    events::EventName, events::FrameEvent, events::SubscribeParams, events::Subscription,
    session::ClientRole, trail::TrailEntryId, trail::TrailSpan, tree::WindowId, wait::Condition,
    wait::WaitEnd, wait::WaitOutcome, wait::WaitParams, wire::ActionName,
};
use flui_semantics::Urgency;
use flui_view::__runtime::LeaseLines;
use flui_view::dev_agent::WindowLease;

use super::agent_semantics::{act_params, answer, counter, find, frame, read};
use super::pump_transaction::manual_clock_ui_runtime;
use super::*;
use crate::sink::{FrameSettlement, FrameSink, Settled};
use crate::ui_runtime::agent_events::MAX_SUBSCRIPTIONS;
use crate::ui_runtime::agent_lease::MAX_LEASE_SUBSCRIPTIONS;

fn window_id(ui_runtime: &UiRuntime) -> WindowId {
    WindowId::from_u64(ui_runtime.presentation_id().as_u64())
        .expect("a presentation id packs a non-zero generation")
}

/// A counter on a manual clock, one frame in, and the driver lease that acts on it.
fn shown() -> (UiRuntime, LeasedWindow, ScriptedSink) {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, window, sink)
}

/// An observer's lease on `window`, a subscriber of its own.
fn observer(ui_runtime: &UiRuntime, window: &LeasedWindow) -> WindowLease {
    let asked = window
        .agent()
        .lease(ClientRole::Observer)
        .expect("the inbox has room");
    answer(ui_runtime, asked).expect("the window admits an observer's lease")
}

/// Subscribes `lease` to `kinds` of its window.
fn subscribe_through(
    ui_runtime: &UiRuntime,
    lease: &WindowLease,
    kinds: &[EventName],
) -> Result<Subscription, ErrorObject> {
    let filters: Vec<EventFilter> = kinds.iter().copied().map(EventFilter::new).collect();
    let reply = lease
        .call::<method::EventsSubscribe>(SubscribeParams::new(filters))
        .expect("the inbox has room");
    answer(ui_runtime, reply)
}

/// A new observer's lease on `window`, subscribed to `kinds`: its stream is the subscriber's.
fn subscribe(
    ui_runtime: &UiRuntime,
    window: &LeasedWindow,
    kinds: &[EventName],
) -> Result<WindowLease, ErrorObject> {
    let lease = observer(ui_runtime, window);
    subscribe_through(ui_runtime, &lease, kinds)?;
    Ok(lease)
}

/// Taps the counter's button, so the next frame publishes a new tree.
fn tap(ui_runtime: &UiRuntime, window: &LeasedWindow) {
    let button = find(&read(ui_runtime, window), "Increment").id;
    let tap = window
        .call::<method::ElementPerformAction>(act_params(window, button, ActionName::Invoke))
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    drop(tap);
}

fn drain(stream: &WindowLease) -> Vec<Event> {
    std::iter::from_fn(|| stream.stream().try_next()).collect()
}

fn names(events: &[Event]) -> Vec<EventName> {
    events.iter().map(Event::name).collect()
}

/// The number of each frame in `events`, which holds nothing else, and whether it was presented.
fn frames(events: &[Event]) -> Vec<(u64, bool)> {
    let frame = |event: &Event| match event {
        Event::WindowFrame(frame) => (frame.frame, frame.presented),
        other => panic!("a frame alone was asked for: {other:?}"),
    };
    events.iter().map(frame).collect()
}

#[test]
fn a_subscriber_hears_a_frame_then_the_tree_it_published() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe(
        &ui_runtime,
        &window,
        &[EventName::WindowFrame, EventName::WindowSnapshotChanged],
    )
    .expect("the window admits it");
    assert!(
        drain(&stream).is_empty(),
        "what happened before the subscription is not replayed"
    );

    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    let events = drain(&stream);
    assert_eq!(
        names(&events),
        [EventName::WindowFrame, EventName::WindowSnapshotChanged]
    );
    let Event::WindowFrame(frame_event) = &events[0] else {
        panic!("a frame event first: {events:?}");
    };
    assert_eq!(frame_event.window, window_id(&ui_runtime));
    assert!(frame_event.presented);
    let Event::WindowSnapshotChanged(published) = &events[1] else {
        panic!("a semantics event second: {events:?}");
    };
    assert_eq!(published.window, window_id(&ui_runtime));

    frame(&ui_runtime, &mut sink);
    assert!(
        drain(&stream).is_empty(),
        "a window with nothing to draw presents no frame, so it emits none"
    );
}

/// A subscription selects the kinds it names of its own window; one that names another window
/// is refused, since that window's events reach a lease on it.
#[test]
fn a_filter_selects_the_kinds_of_its_own_window_and_names_no_other() {
    let (ui_runtime, window, mut sink) = shown();
    let trees = subscribe(&ui_runtime, &window, &[EventName::WindowSnapshotChanged])
        .expect("the window admits it");
    let other = observer(&ui_runtime, &window);
    let mut filter = EventFilter::new(EventName::WindowFrame);
    filter.window = Some(
        WindowId::from_u64(window_id(&ui_runtime).as_u64() + 1).expect("another window number"),
    );
    let refused = match other.call::<method::EventsSubscribe>(SubscribeParams::new(vec![filter])) {
        Err(refused) => refused,
        Ok(reply) => answer(&ui_runtime, reply).expect_err("another window's events are not here"),
    };
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");

    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    assert_eq!(names(&drain(&trees)), [EventName::WindowSnapshotChanged]);
    assert!(
        drain(&other).is_empty(),
        "the refused subscription selects nothing on this window"
    );
}

#[test]
fn a_subscription_names_at_least_one_event() {
    let (ui_runtime, window, _sink) = shown();
    let error = subscribe(&ui_runtime, &window, &[]).expect_err("nothing to stream");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

/// A frame and its tree reach a subscription under the names of ADR-0403 §5; the close is held
/// by `a_closing_window_ends_every_stream_after_a_last_window_event`.
#[test]
fn each_emitted_event_arrives_under_its_name() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe(
        &ui_runtime,
        &window,
        &[EventName::WindowFrame, EventName::WindowSnapshotChanged],
    )
    .expect("the window admits it");
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    let events = drain(&stream);
    assert_eq!(
        names(&events),
        [EventName::WindowFrame, EventName::WindowSnapshotChanged]
    );
    let spelled: Vec<&str> = events.iter().map(|event| event.name().name()).collect();
    assert_eq!(spelled, ["window.frame", "window.snapshot_changed"]);
}

/// A tree that is read says which frame it is in, by the number the frame's event has: a reader
/// that hears of a later one knows that it may read something else, and one whose reading asked
/// for a frame of its own, as a reading of the layers does, knows that frame for its own.
#[test]
fn a_reading_of_a_tree_names_the_frame_it_is_in() {
    use flui_protocol::inspect::{InspectParams, InspectReading};

    use crate::sink::SubmitVerdict;

    let (ui_runtime, window, mut sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let whole = InspectParams::new(window_id(&ui_runtime));
    let of_widgets = |params: &InspectParams| -> InspectReading {
        let reply = window
            .call::<method::InspectWidgetTree>(params.clone())
            .expect("the inbox has room");
        answer(&ui_runtime, reply).expect("the widgets are read")
    };
    let of_layers = |sink: &mut ScriptedSink| -> InspectReading {
        let mut reply = window
            .call::<method::InspectLayerTree>(whole.clone())
            .expect("the inbox has room");
        let _report = ui_runtime.drain_commands();
        frame(&ui_runtime, sink);
        reply
            .try_take()
            .expect("the window showed a scene")
            .expect("the layers are read")
    };
    let told = || frames(&drain(&stream));

    let before = of_widgets(&whole).frame.expect("a window has a frame");
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    assert_eq!(told(), [(before + 1, true)], "the tap shows a later one");
    assert_eq!(of_widgets(&whole).frame, Some(before + 1));

    assert_eq!(of_layers(&mut sink).frame, Some(before + 2));
    assert_eq!(
        told(),
        [(before + 2, true)],
        "the frame the reading asked for"
    );
    assert_eq!(of_widgets(&whole).frame, Some(before + 2));

    // The backend found nothing changed: the window shows the frame before still.
    let mut unchanged = ScriptedSink::new(|_, _| SubmitVerdict::NoPresent);
    assert_eq!(of_layers(&mut unchanged).frame, Some(before + 2));
    assert!(told().is_empty(), "and no frame is told");
}

/// A frame is told as it is counted, in the order in which the window showed and skipped them, by
/// the number a reading taken then names.
#[test]
fn frames_are_told_in_their_order() {
    let (ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let last = ui_runtime.presentations.primary().last_frame_number();
    let mut skips_the_second = ScriptedSink::new(|call, _| match call {
        1 => SubmitVerdict::Retry,
        _ => SubmitVerdict::Presented,
    });
    for _ in 0..3 {
        tap(&ui_runtime, &window);
        frame(&ui_runtime, &mut skips_the_second);
    }
    assert_eq!(
        frames(&drain(&stream)),
        [(last + 1, true), (last + 2, false), (last + 3, true)]
    );
}

/// The one frame that `stream` was told of.
fn told(stream: &WindowLease) -> FrameEvent {
    match drain(stream).as_slice() {
        [Event::WindowFrame(frame)] => **frame,
        other => panic!("one frame was drawn: {other:?}"),
    }
}

/// The application's trail as the agent of the primary window reads it.
fn trail(ui_runtime: &UiRuntime) -> Trail {
    let agent = ui_runtime.presentations.primary().dev_agent.borrow();
    let agent = agent.as_ref().expect("the window was handed out");
    agent.trail.trail().clone()
}

/// The part of the trail after entry `since`, up to entry `until` itself.
fn span(since: u64, until: u64) -> Option<TrailSpan> {
    TrailSpan::new(
        TrailEntryId::from_u64(since),
        TrailEntryId::from_u64(until).expect("an entry"),
    )
}

/// The code that ran since the last frame that presented led to a frame: the one that shows what a
/// skipped one did not is told of all of it, and the next one only of what came after.
#[test]
fn a_frame_names_the_code_that_ran_since_the_last_one_that_presented() {
    let (ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let trail = trail(&ui_runtime);
    let mut skips_the_first = ScriptedSink::new(|call, _| match call {
        0 => SubmitVerdict::Retry,
        _ => SubmitVerdict::Presented,
    });
    let mut change = || {
        tap(&ui_runtime, &window);
        trail.add(None, None, Ran::Key { taken: true });
        frame(&ui_runtime, &mut skips_the_first);
        (told(&stream), trail.last_seq())
    };
    // The frame that was shown before the subscription.
    let (skipped, first) = change();
    let (shown, second) = change();
    let (next, third) = change();
    assert!(!skipped.presented && shown.presented && next.presented);
    let before = skipped.trail.expect("code ran").since;
    assert_eq!(
        [skipped.trail, shown.trail, next.trail],
        [
            TrailSpan::new(before, TrailEntryId::from_u64(first).expect("an entry")),
            TrailSpan::new(before, TrailEntryId::from_u64(second).expect("an entry")),
            span(second, third),
        ]
    );
}

/// What ran while a frame waited for its raster thread is the next one's: it is not in the picture.
#[test]
fn a_queued_frame_names_no_code_that_ran_after_it_was_painted() {
    let (mut ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let trail = trail(&ui_runtime);
    let ran = || {
        trail.add(None, None, Ran::Key { taken: true });
        trail.last_seq()
    };
    tap(&ui_runtime, &window);
    let painted = ran();
    let mut queues = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    frame(&ui_runtime, &mut queues);
    let after = trail.last_seq().max(painted);
    let later = ran();

    let settlement = FrameSettlement::new(
        address(&ui_runtime),
        queues.epochs[0],
        SubmitVerdict::Presented,
    );
    assert_eq!(ui_runtime.settle_frame(settlement), Settled::Applied);
    let queued = told(&stream).trail.expect("code ran");
    assert_eq!(queued.until.get(), after);

    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let next = told(&stream).trail.expect("code ran");
    assert_eq!(next.since.map(TrailEntryId::get), Some(after));
    assert!(next.until.get() >= later);
}

/// A view whose build takes 3 ms of the window's clock.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Slow(ManualClock);

impl StatelessView for Slow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.advance(Duration::from_millis(3));
        flui_widgets::SizedBox::square(10.0)
    }
}

/// A frame says when its build began and what each part of it took, and how long its display
/// shows one; a fault found after it was told is told with none of it.
#[test]
fn a_frame_says_what_it_took() {
    let clock = ManualClock::new();
    let mut ui_runtime = manual_clock_ui_runtime(&clock);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    super::agent_perf::on_display(&ui_runtime, Duration::from_millis(2));
    ui_runtime
        .enter(|ui_runtime| {
            ui_runtime
                .attach_root_widget_to_for_test(ui_runtime.presentation_id(), &Slow(clock.clone()))
        })
        .expect("the view attaches");
    clock.advance(Duration::from_millis(20));
    let began = clock.elapsed();
    let mut sink = ScriptedSink::new(move |_, _| {
        clock.advance(Duration::from_millis(5));
        SubmitVerdict::Presented
    });
    frame(&ui_runtime, &mut sink);
    let frame = told(&stream);
    let work = frame.work.expect("the frame was built");
    assert_eq!(u128::from(work.began_us), began.as_micros());
    assert_eq!(
        (work.build_us, work.layout_us, work.paint_us),
        (3_000, 0, 0)
    );
    assert_eq!(work.took_us, 3_000);
    assert_eq!(frame.time_us, Some(work.began_us + 3_000 + 5_000));
    assert_eq!((work.period_us, work.is_late()), (Some(2_000), Some(true)));

    lose(&mut ui_runtime, sink.epochs[0]);
    let lost = told(&stream);
    assert_eq!((lost.frame, lost.presented), (frame.frame, false));
    assert_eq!((lost.time_us, lost.work), (None, None));
}

/// The GPU reports that the shown frame of `epoch` was lost, which is drawn again at once.
fn lose(ui_runtime: &mut UiRuntime, epoch: FrameEpoch) {
    let address = address(ui_runtime);
    let fault = GpuFault::Validation;
    let lost = ui_runtime.correct_settled_frame(address, epoch, SubmitVerdict::Retry, fault);
    assert_eq!(lost, Settled::Applied);
}

/// What led to a frame that was lost after it was told as presented led to the next one, which
/// shows it first; where a later frame has shown it by then, that one was told of its own alone.
#[test]
fn what_led_to_a_lost_frame_led_to_the_next_one_that_presented() {
    let (mut ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let trail = trail(&ui_runtime);
    let mut sink = ScriptedSink::always_presents();
    let mut change = |ui_runtime: &UiRuntime| {
        tap(ui_runtime, &window);
        trail.add(None, None, Ran::Key { taken: true });
        frame(ui_runtime, &mut sink);
        let frame = told(&stream);
        let epoch = *sink.epochs.last().expect("a frame was submitted");
        (frame, frame.trail.expect("code ran"), epoch)
    };
    let (first, of_first, _) = change(&ui_runtime);
    let (second, _, lost) = change(&ui_runtime);
    lose(&mut ui_runtime, lost);
    assert_eq!(frames(&drain(&stream)), [(second.frame, false)]);

    let (third, of_third, older) = change(&ui_runtime);
    assert_eq!(third.frame, first.frame + 2, "a lost frame takes no number");
    assert_eq!(of_third.since, Some(of_first.until));

    let (fourth, of_fourth, _) = change(&ui_runtime);
    lose(&mut ui_runtime, older);
    assert_eq!(frames(&drain(&stream)), [(third.frame, false)]);
    let (fifth, of_fifth, _) = change(&ui_runtime);
    assert_eq!(fifth.frame, fourth.frame + 1);
    assert_eq!(of_fifth.since, Some(of_fourth.until));
}

/// Two fingers press the button's window and leave it, each time in one packet.
fn touch_with_two_fingers(ui_runtime: &UiRuntime) {
    for touch in [make_down_event_for_id, make_up_event_for_id] {
        let finger = |id: u64| {
            let id = PointerId::try_from(id).expect("a finger");
            touch(id, Offset::new(4.0, 6.0), PointerKind::Touch).expect("a finite point")
        };
        let both = PointerFrame::try_new(vec![finger(2), finger(3)]).expect("two events");
        give(ui_runtime, PlatformInput::PointerFrame(both));
    }
}

fn give(ui_runtime: &UiRuntime, input: PlatformInput) {
    let id = ui_runtime.presentation_id();
    ui_runtime.enter(|ui_runtime| ui_runtime.handle_input_addressed(id, input));
}

/// What `stream` told of the input it was given, which is all it told.
fn journalled(stream: &WindowLease) -> Vec<u64> {
    let entry = |event: &Event| match event {
        Event::InputEntryAdded(added) => added.entry.seq,
        other => panic!("no frame has settled: {other:?}"),
    };
    drain(stream).iter().map(entry).collect()
}

/// The host has shown the frames of `queues`, and `stream` tells what led to each.
fn show(
    ui_runtime: &mut UiRuntime,
    queues: &mut ScriptedSink,
    stream: &WindowLease,
) -> Vec<Option<JournalSpan>> {
    let show = |epoch| {
        let settlement = FrameSettlement::new(address(ui_runtime), epoch, SubmitVerdict::Presented);
        assert_eq!(ui_runtime.settle_frame(settlement), Settled::Applied);
        told(stream).inputs
    };
    std::mem::take(&mut queues.epochs)
        .into_iter()
        .map(show)
        .collect()
}

/// A press that the window holds until a frame shows the tree it is for led to no frame that was
/// painted before it was delivered.
#[test]
fn input_held_for_a_frame_led_to_the_one_after_its_delivery() {
    let (mut ui_runtime, window, _sink) = shown();
    let kinds = [EventName::WindowFrame, EventName::InputEntryAdded];
    let stream = subscribe(&ui_runtime, &window, &kinds).expect("the window admits it");
    let mut queues = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut queues);
    touch_with_two_fingers(&ui_runtime);
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut queues);
    let held = journalled(&stream);
    assert_eq!(held.len(), 4);

    let led = show(&mut ui_runtime, &mut queues, &stream);
    assert_eq!(led, [None, None], "the press has reached no code");
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let shows_it = told(&stream).inputs.expect("the press was delivered");
    assert_eq!((shows_it.from, shows_it.to), (held[0], held[3]));
}

/// A key is delivered at once, and led to the next frame though the window holds a pointer that
/// came after it.
#[test]
fn a_key_led_to_a_frame_that_a_held_pointer_did_not() {
    let (mut ui_runtime, window, _sink) = shown();
    let kinds = [EventName::WindowFrame, EventName::InputEntryAdded];
    let stream = subscribe(&ui_runtime, &window, &kinds).expect("the window admits it");
    let mut queues = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut queues);
    give(
        &ui_runtime,
        PlatformInput::Keyboard(KeyEventBuilder::new(Code::KeyA).build()),
    );
    // The journal has no entry of a pointer that enters the window.
    let mouse = PointerSource::new(PointerId::try_from(1).expect("a mouse"), PointerKind::Mouse);
    let enters = PointerEvent::Enter(PointerSignal::new(mouse, EventTime::from_nanos(0)));
    give(&ui_runtime, PlatformInput::Pointer(enters));
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut queues);
    let [key] = journalled(&stream)[..] else {
        panic!("a key alone is journalled")
    };

    let led = show(&mut ui_runtime, &mut queues, &stream);
    assert_eq!(led, [None, Some(JournalSpan { from: key, to: key })]);
}

/// An agent that is handed a window which holds input already is told of what comes after it by
/// the same rule: it waits behind the first.
#[test]
fn input_held_behind_what_no_agent_saw_led_to_no_frame_before_its_delivery() {
    let clock = ManualClock::new();
    let mut ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let mut queues = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    frame(&ui_runtime, &mut queues);
    touch_with_two_fingers(&ui_runtime);

    let window = ui_runtime.leased_window(ui_runtime.presentation_id());
    let window = window.expect("the ui_runtime hosts its primary presentation");
    let kinds = [EventName::WindowFrame, EventName::InputEntryAdded];
    let stream = subscribe(&ui_runtime, &window, &kinds).expect("the window admits it");
    touch_with_two_fingers(&ui_runtime);
    frame(&ui_runtime, &mut queues);
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut queues);
    let held = journalled(&stream);
    assert_eq!(held.len(), 4);

    let led = show(&mut ui_runtime, &mut queues, &stream);
    assert!(led.len() > 1, "a frame was painted with the agent there");
    assert!(led.iter().all(Option::is_none), "{led:?}");
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let shows_it = told(&stream).inputs.expect("the press was delivered");
    assert_eq!((shows_it.from, shows_it.to), (held[0], held[3]));
}

fn address(ui_runtime: &UiRuntime) -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.presentation_id(),
    }
}

/// A sink with a raster thread of its own gives a frame's verdict after the frame's turn, and an
/// app that has gone idle takes no other: the frame is told as it settles, and the waits for it are
/// answered then.
#[test]
fn a_frame_that_settles_after_its_turn_is_told_with_no_other_turn() {
    let (mut ui_runtime, window, _sink) = shown();
    // As an application's host does, which answers for its own half after its own turns alone.
    ui_runtime.composes_host_half = true;
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let mut waits = WaitParams::new(
        window_id(&ui_runtime),
        Condition::Event(EventFilter::new(EventName::WindowFrame)),
    );
    waits.timeout_ms = Some(60_000);
    let last = ui_runtime.presentations.primary().last_frame_number();
    tap(&ui_runtime, &window);
    let mut wait = window
        .call::<method::WaitUntil>(waits)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    let mut queues = ScriptedSink::new(|_, _| SubmitVerdict::Queued);
    frame(&ui_runtime, &mut queues);
    assert!(drain(&stream).is_empty(), "nothing is known of it yet");
    assert!(wait.try_take().is_none());

    let settlement = FrameSettlement::new(
        address(&ui_runtime),
        queues.epochs[0],
        SubmitVerdict::Presented,
    );
    assert_eq!(ui_runtime.settle_frame(settlement), Settled::Applied);
    assert_eq!(frames(&drain(&stream)), [(last + 1, true)]);
    let outcome: WaitOutcome = wait
        .try_take()
        .expect("the settlement answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
}

/// A frame that was told as shown and turns out to have failed is told once more, as not shown,
/// to an application that takes no other turn.
#[test]
fn a_fault_found_after_a_frame_is_told_with_no_other_turn() {
    let (mut ui_runtime, window, _sink) = shown();
    ui_runtime.composes_host_half = true;
    tap(&ui_runtime, &window);
    let mut presents = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut presents);
    let shown = ui_runtime.presentations.primary().last_frame_number();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let mut waits = WaitParams::new(
        window_id(&ui_runtime),
        Condition::Event(EventFilter::new(EventName::WindowFrame)),
    );
    waits.timeout_ms = Some(60_000);
    let mut wait = window
        .call::<method::WaitUntil>(waits)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    assert!(wait.try_take().is_none());

    let epoch = *presents.epochs.last().expect("the frame reached the sink");
    lose(&mut ui_runtime, epoch);
    assert_eq!(frames(&drain(&stream)), [(shown, false)]);
    let outcome = wait
        .try_take()
        .expect("the correction answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
}

/// Has the primary window's widgets say `message`; the frame after sends it.
fn say(ui_runtime: &UiRuntime, message: &str) {
    let state = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is open");
    state
        .pipeline()
        .with_mut(flui_rendering::pipeline::PipelineOwner::announcements)
        .expect("the pipeline announces")
        .announcer(Arc::new(|| {}))
        .announce(message, Urgency::Polite)
        .expect("an open window accepts a message");
}

/// What the announcement events of `events` said, with each one's number; it holds nothing else.
fn said(events: &[Event]) -> Vec<(u64, &str)> {
    let mut said = Vec::new();
    for event in events {
        let Event::WindowAnnouncementAdded(told) = event else {
            panic!("an announcement alone was asked for: {event:?}");
        };
        said.push((told.announcement.seq, told.announcement.message.as_str()));
    }
    said
}

/// A message is told once, after the frame that sent it, to a subscription and to a wait.
#[test]
fn an_announcement_reaches_a_subscription_and_a_wait() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe(&ui_runtime, &window, &[EventName::WindowAnnouncementAdded])
        .expect("a window tells of its announcements");
    let mut params = WaitParams::new(
        window.id(),
        Condition::Event(EventFilter::new(EventName::WindowAnnouncementAdded)),
    );
    params.timeout_ms = Some(60_000);
    let mut wait = window
        .call::<method::WaitUntil>(params)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();

    say(&ui_runtime, "Saved");
    say(&ui_runtime, "Sent");
    assert_eq!(said(&drain(&stream)), [], "no frame has sent them");
    assert!(wait.try_take().is_none());

    frame(&ui_runtime, &mut sink);
    assert_eq!(said(&drain(&stream)), [(1, "Saved"), (2, "Sent")]);
    let outcome = wait
        .try_take()
        .expect("the frame that sent the message answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);

    frame(&ui_runtime, &mut sink);
    assert_eq!(said(&drain(&stream)), [], "each is told once");
}

/// What a screen reader was told before an agent came is the journal's, not an event's, also where
/// the semantics it was told through stopped in between.
#[test]
fn an_announcement_made_before_the_agent_came_is_not_told() {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let mut sink = ScriptedSink::always_presents();
    let reader = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is open")
        .semantics_host()
        .ensure_semantics();
    frame(&ui_runtime, &mut sink);
    say(&ui_runtime, "Before");
    frame(&ui_runtime, &mut sink);
    drop(reader);
    frame(&ui_runtime, &mut sink);

    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let stream = subscribe(&ui_runtime, &window, &[EventName::WindowAnnouncementAdded])
        .expect("a window tells of its announcements");
    frame(&ui_runtime, &mut sink);
    say(&ui_runtime, "After");
    frame(&ui_runtime, &mut sink);
    assert_eq!(said(&drain(&stream)), [(2, "After")]);
}

/// A filter that can select nothing is refused by a subscription and by a wait, however deep the
/// wait's condition names it, and every other event of the vocabulary is admitted by both.
#[test]
fn a_filter_that_can_select_nothing_is_refused() {
    let (ui_runtime, window, _sink) = shown();
    let other = WindowId::nth(9).expect("a window that is not open");
    let mut cases: Vec<(EventFilter, Option<ErrorCode>)> = EventName::ALL
        .iter()
        .map(|&event| {
            let refused = match event {
                EventName::WindowOpened => Some(ErrorCode::NotSupported),
                EventName::EventsGap
                | EventName::RecordingRow
                | EventName::RecordingNativeLine
                | EventName::AppReloaded => Some(ErrorCode::InvalidArgument),
                _ => None,
            };
            (EventFilter::new(event), refused)
        })
        .collect();
    let mut elsewhere = EventFilter::new(EventName::WindowFrame);
    elsewhere.window = Some(other);
    cases.push((elsewhere, Some(ErrorCode::InvalidArgument)));

    for (filter, refused) in cases {
        let lease = observer(&ui_runtime, &window);
        let subscribed = lease
            .call::<method::EventsSubscribe>(SubscribeParams::new(vec![
                EventFilter::new(EventName::WindowFrame),
                filter,
            ]))
            .and_then(|asked| answer(&ui_runtime, asked));
        assert_eq!(
            subscribed.err().map(|error| error.code),
            refused,
            "{filter:?}"
        );

        let nested = Condition::Any(vec![
            Condition::Settled,
            Condition::All(vec![Condition::Event(filter), Condition::Settled]),
        ]);
        let mut waiting = lease
            .call::<method::WaitUntil>(WaitParams::new(window.id(), nested))
            .expect("the inbox has room");
        let _report = ui_runtime.drain_commands();
        let answered = waiting.try_take().map(|answer| {
            answer.expect_err("a wait parked for the host's list answers nothing here")
        });
        assert_eq!(answered.map(|error| error.code), refused, "{filter:?}");
    }
}

#[test]
fn a_reader_that_falls_behind_is_told_how_many_events_it_missed() {
    let (ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let state = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is open");
    let emit = |number: u64| {
        state.emit_agent_event(Event::WindowFrame(Box::new(FrameEvent::new(
            window.id(),
            number,
            true,
        ))));
    };
    let capacity = LeaseLines::CAPACITY as u64;
    for number in 1..=capacity + 44 {
        emit(number);
    }

    let queued = drain(&stream);
    assert_eq!(
        queued.len(),
        LeaseLines::CAPACITY,
        "the stream holds its capacity"
    );
    assert!(
        queued
            .iter()
            .all(|event| event.name() == EventName::WindowFrame)
    );

    emit(capacity + 45);
    let next = drain(&stream);
    assert_eq!(
        names(&next),
        [EventName::EventsGap, EventName::WindowFrame],
        "the next event that fits comes after the gap"
    );
    let Event::EventsGap(gap) = &next[0] else {
        panic!("a gap first: {next:?}");
    };
    assert_eq!(gap.missed, 44, "44 frames past the capacity");
    let Event::WindowFrame(last) = &next[1] else {
        panic!("a frame second: {next:?}");
    };
    assert_eq!(last.frame, capacity + 45);
}

/// A lease holds at most `MAX_LEASE_SUBSCRIPTIONS` subscriptions and a window
/// `MAX_SUBSCRIPTIONS` over its leases; past either the next is refused `busy`, and an ended
/// subscription frees its place.
#[test]
fn a_lease_and_a_window_admit_a_bounded_number_of_subscriptions() {
    let (ui_runtime, window, _sink) = shown();
    let leases: Vec<WindowLease> = (0..MAX_SUBSCRIPTIONS / MAX_LEASE_SUBSCRIPTIONS)
        .map(|_| observer(&ui_runtime, &window))
        .collect();
    let mut held = Vec::new();
    for lease in &leases {
        for _ in 0..MAX_LEASE_SUBSCRIPTIONS {
            held.push(
                subscribe_through(&ui_runtime, lease, &[EventName::WindowFrame])
                    .expect("within the caps"),
            );
        }
    }
    let past_lease = subscribe_through(&ui_runtime, &leases[0], &[EventName::WindowFrame])
        .expect_err("past the lease's cap");
    let past_window = subscribe_through(&ui_runtime, &window, &[EventName::WindowFrame])
        .expect_err("past the window's cap, though this lease holds none");
    for error in [past_lease, past_window] {
        assert!(
            error.message.contains("event subscriptions"),
            "busy because a cap is reached: {}",
            error.message
        );
        assert_eq!((error.code, error.retry), (ErrorCode::Busy, Retry::Soon));
    }

    let ended = leases[0]
        .call::<method::EventsUnsubscribe>(held[0])
        .expect("the inbox has room");
    answer(&ui_runtime, ended).expect("the lease's own subscription ends");
    let again = subscribe_through(&ui_runtime, &window, &[EventName::WindowFrame]);
    assert!(
        again.is_ok(),
        "an ended subscription frees its place: {again:?}"
    );
}

#[test]
fn a_closing_window_ends_every_stream_after_a_last_window_event() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowClosed]).expect("the window admits it");
    assert!(!stream.stream().is_finished());

    assert!(ui_runtime.close_presentation_entered(second));
    let events = drain(&stream);
    assert_eq!(names(&events), [EventName::WindowClosed]);
    let Event::WindowClosed(closed) = &events[0] else {
        panic!("a window event: {events:?}");
    };
    assert_eq!(
        closed.window,
        window.id(),
        "the event names the closed window"
    );
    assert!(stream.stream().is_finished(), "nothing follows the close");
}

#[test]
fn a_wait_on_an_event_is_satisfied_by_the_next_one_the_window_emits() {
    let (ui_runtime, window, mut sink) = shown();
    let wait = |condition: Condition| {
        let mut params = WaitParams::new(window_id(&ui_runtime), condition);
        params.timeout_ms = Some(60_000);
        let reply = window
            .call::<method::WaitUntil>(params)
            .expect("the inbox has room");
        let _report = ui_runtime.drain_commands();
        reply
    };
    let mut on_tree = wait(Condition::Event(EventFilter::new(
        EventName::WindowSnapshotChanged,
    )));
    let mut on_close = wait(Condition::Event(EventFilter::new(EventName::WindowClosed)));
    assert!(
        on_tree.try_take().is_none(),
        "the tree the first frame published came before the wait"
    );

    frame(&ui_runtime, &mut sink);
    assert!(
        on_tree.try_take().is_none(),
        "a frame that changed nothing publishes no revision"
    );

    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    let outcome: WaitOutcome = on_tree
        .try_take()
        .expect("the frame that published the new tree answered")
        .expect("the wait ran");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert!(
        on_close.try_take().is_none(),
        "the window has not closed, so the wait on it holds out"
    );
}

#[test]
fn a_reader_that_fell_behind_still_sees_the_window_close() {
    let mut ui_runtime = UiRuntime::for_test();
    let second = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .leased_window(second)
        .expect("the ui_runtime hosts the second presentation");
    let stream = subscribe_to(
        &ui_runtime,
        &window,
        &[EventName::WindowFrame, EventName::WindowClosed],
    );
    let state = ui_runtime
        .presentations
        .get(second)
        .expect("the second presentation is open");
    let second_window = WindowId::from_u64(second.as_u64()).expect("a generation");
    for number in 1..=LeaseLines::CAPACITY as u64 + 44 {
        state.emit_agent_event(Event::WindowFrame(Box::new(FrameEvent::new(
            second_window,
            number,
            true,
        ))));
    }

    assert!(ui_runtime.close_presentation_entered(second));
    let events = drain(&stream);
    let tail = &events[events.len() - 2..];
    assert!(
        matches!(tail, [Event::EventsGap(_), Event::WindowClosed(_)]),
        "the gap, then the close: {tail:?}"
    );
    assert!(stream.stream().is_finished());
}

#[test]
fn a_window_that_has_published_no_tree_reports_none() {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let stream = subscribe_to(&ui_runtime, &window, &[EventName::WindowSnapshotChanged]);

    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    assert!(
        drain(&stream).is_empty(),
        "an owner with no root has published nothing"
    );
}

#[test]
fn a_subscription_to_semantics_keeps_the_window_collecting_them() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe_to(&ui_runtime, &window, &[EventName::WindowSnapshotChanged]);
    drop(window);
    let collecting = || {
        ui_runtime
            .presentations
            .get(ui_runtime.presentation_id())
            .expect("the primary presentation is open")
            .pipeline()
            .with(flui_rendering::PipelineOwner::semantics_enabled)
    };

    frame(&ui_runtime, &mut sink);
    assert!(collecting(), "the subscription holds the window collecting");
    drop(stream);
    // The lease's end is served at the next drain, and the window stops collecting at the
    // frame after.
    let _report = ui_runtime.drain_commands();
    frame(&ui_runtime, &mut sink);
    assert!(
        !collecting(),
        "an ended lease's subscription no longer holds it"
    );
}

#[test]
fn a_frame_that_unwound_in_a_callback_is_still_reported() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe_to(&ui_runtime, &window, &[EventName::WindowFrame]);
    tap(&ui_runtime, &window);
    ui_runtime
        .scheduler()
        .add_post_frame_callback(Box::new(|_| panic!("a post-frame callback panics")));

    let unwound = flui_foundation::panic::catch(|| {
        frame(&ui_runtime, &mut sink);
    });
    assert!(unwound.is_err(), "the task's panic leaves the frame");
    let events = drain(&stream);
    assert_eq!(
        names(&events),
        [EventName::WindowFrame],
        "the frame was presented"
    );
}

fn subscribe_to(ui_runtime: &UiRuntime, window: &LeasedWindow, kinds: &[EventName]) -> WindowLease {
    subscribe(ui_runtime, window, kinds).expect("the window admits it")
}

#[test]
fn a_frame_that_unwound_before_the_pipeline_counts_for_no_wait() {
    let (ui_runtime, window, mut sink) = shown();
    let mut params = WaitParams::new(window_id(&ui_runtime), Condition::Frames(1));
    params.timeout_ms = Some(60_000);
    let mut parked = window
        .call::<method::WaitUntil>(params)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    assert!(parked.try_take().is_none(), "no frame has come since");
    // A ready task is polled when the frame opens, before its pipeline.
    let _task = ui_runtime
        .owner_frame()
        .async_driver()
        .spawn_local(Box::pin(async {
            panic!("a task panics before the pipeline")
        }));

    let unwound = flui_foundation::panic::catch(|| {
        frame(&ui_runtime, &mut sink);
    });
    assert!(unwound.is_err(), "the task's panic leaves the frame");
    assert!(
        parked.try_take().is_none(),
        "no frame was rendered, so the wait stays parked"
    );
}

#[test]
fn a_subscription_is_answered_before_the_platform_wake_runs() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let panic_on_wake = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&panic_on_wake);
    let ui_runtime = new_runtime(Arc::new(move || {
        assert!(!gate.load(Ordering::Acquire), "wake probe");
    }))
    .expect("a runtime");
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut reply = window
        .call::<method::EventsSubscribe>(SubscribeParams::new(vec![EventFilter::new(
            EventName::WindowSnapshotChanged,
        )]))
        .expect("the inbox has room");
    panic_on_wake.store(true, Ordering::Release);

    let unwound = flui_foundation::panic::catch(|| ui_runtime.drain_commands());
    assert!(unwound.is_err(), "the platform's wake panics");
    assert!(
        reply
            .try_take()
            .expect("the owner answered before the wake")
            .is_ok(),
        "the subscription is registered and answered"
    );
}

#[test]
fn a_wake_that_panics_while_a_frame_is_reported_does_not_replace_the_frames_failure() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let panic_on_wake = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&panic_on_wake);
    let ui_runtime = new_runtime(Arc::new(move || {
        assert!(!gate.load(Ordering::Acquire), "wake probe");
    }))
    .expect("a runtime");
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    // A wait that outlives the frame: evaluating it asks the platform for another one.
    let mut params = WaitParams::new(window_id(&ui_runtime), Condition::Frames(5));
    params.timeout_ms = Some(60_000);
    let _parked = window
        .call::<method::WaitUntil>(params)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    tap(&ui_runtime, &window);
    ui_runtime
        .scheduler()
        .add_post_frame_callback(Box::new(|_| panic!("the frame's own failure")));
    panic_on_wake.store(true, Ordering::Release);

    let unwound = flui_foundation::panic::catch(|| {
        frame(&ui_runtime, &mut sink);
    })
    .expect_err("the callback's panic leaves the frame");
    panic_on_wake.store(false, Ordering::Release);
    assert_eq!(
        unwound.payload().downcast_ref::<&str>(),
        Some(&"the frame's own failure"),
        "the wake's panic did not replace it"
    );
}

#[test]
fn frames_drawn_before_the_first_window_is_vended_are_not_replayed() {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    // The first frame is skipped and its retry presented, so the presentation has frames of
    // both kinds before any agent serves it, and no frame reports to one.
    let mut sink = ScriptedSink::fails_once_then_presents(SubmitVerdict::Retry);
    frame(&ui_runtime, &mut sink);
    frame(&ui_runtime, &mut sink);
    let (presented, skipped) = {
        let state = ui_runtime
            .presentations
            .get(ui_runtime.presentation_id())
            .expect("the primary presentation");
        (state.frames_rendered(), state.frames_dropped())
    };
    assert!(
        presented > 0 && skipped > 0,
        "a frame of each kind was shown before the vend: {presented} presented, {skipped} skipped"
    );

    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    // Vending the window asks for a frame, which builds the tree it reads; the tap then has the
    // next frame present the new count.
    frame(&ui_runtime, &mut sink);
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);

    let heard: Vec<(u64, bool)> = drain(&stream)
        .iter()
        .map(|event| match event {
            Event::WindowFrame(frame) => (frame.frame, frame.presented),
            other => panic!("only frame events were asked for: {other:?}"),
        })
        .collect();
    assert_eq!(
        heard,
        [(presented + skipped + 1, true)],
        "the subscriber hears the one frame presented after it, numbered after the frames \
         already presented and skipped"
    );
}

#[test]
fn a_runtime_that_vended_no_window_drops_agent_commands_unanswered() {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let presentation_id = ui_runtime.presentation_id();
    let sender = ui_runtime.command_sender();
    let (reply, mut leased) = flui_view::__runtime::reply_pair();
    sender
        .send(UiCommand::AgentLeaseOpen {
            presentation_id,
            role: ClientRole::Observer,
            reply,
        })
        .expect("the inbox has room");

    let report = ui_runtime.drain_commands();
    assert_eq!(
        (report.invoked, report.dropped_stale),
        (0, 1),
        "no agent side serves it: it is dropped as stale"
    );
    let code = leased
        .try_take()
        .expect("a dropped reply answers at once")
        .expect_err("the lease was never opened")
        .code;
    assert_eq!(
        code,
        ErrorCode::ShuttingDown,
        "a dropped reply reads as an owner that went without answering"
    );
}

#[test]
fn a_window_vended_again_after_collection_stopped_reports_the_rebuilt_tree() {
    let (ui_runtime, window, mut sink) = shown();
    drop(window);
    // With every handle gone, collection stops on the next frame.
    frame(&ui_runtime, &mut sink);

    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let trees = subscribe(&ui_runtime, &window, &[EventName::WindowSnapshotChanged])
        .expect("the window admits it");
    frame(&ui_runtime, &mut sink);
    assert_eq!(
        names(&drain(&trees)),
        [EventName::WindowSnapshotChanged],
        "the tree collection rebuilt is a new one to the subscriber, whatever its revision"
    );
}

/// A waker whose destructor panics.
struct PanicsWhenDropped;

#[expect(
    clippy::manual_noop_waker,
    reason = "the waker exists for its destructor, which `Waker::noop` has not"
)]
impl std::task::Wake for PanicsWhenDropped {
    fn wake(self: std::sync::Arc<Self>) {}
}

impl Drop for PanicsWhenDropped {
    fn drop(&mut self) {
        panic!("the reader's waker panicked as it was destroyed");
    }
}

/// A lease's stream holds its reader's waker, whose destructor is the reader's code: the owner
/// destroys the stream's last copy contained as the lease ends, so the frame that ends it presents
/// and the window still takes and serves subscriptions.
#[test]
fn a_reader_whose_waker_panics_as_it_is_destroyed_leaves_the_window_serving() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("subscribed");
    let waker = std::task::Waker::from(std::sync::Arc::new(PanicsWhenDropped));
    stream.stream().register(&waker);
    drop(waker);
    drop(stream);

    let framed = flui_foundation::panic::catch(|| {
        frame(&ui_runtime, &mut sink);
    });
    assert!(framed.is_ok(), "the waker's panic stays out of the frame");

    let next =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("subscribed again");
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    assert!(
        names(&drain(&next)).contains(&EventName::WindowFrame),
        "the window still reports its frames"
    );
}

/// How long a test waits for a reader thread before it calls the read hung.
const READER_BOUND: std::time::Duration = std::time::Duration::from_secs(20);

/// Reads `stream` on a thread of its own, as an agent does, and hands back what the read
/// returned with the time it took. The owner thread keeps the runtime, which is not `Send`.
fn read_on_thread(
    stream: WindowLease,
    timeout: std::time::Duration,
) -> std::sync::mpsc::Receiver<(Option<Event>, std::time::Duration)> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let event = stream.stream().recv_timeout(timeout);
        let _ = sender.send((event, started.elapsed()));
    });
    receiver
}

/// Gives a reader thread time to park, so that what the owner does next has to wake it. A
/// reader that is late still gets its answer, without the wake being tried.
pub(super) fn let_the_reader_park() {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0634: a thread that parked in the queue's own wait tells nobody"
    )]
    std::thread::sleep(std::time::Duration::from_millis(200));
}

/// Runs `scenario` on a thread that owns its runtime, and waits for its answer up to
/// [`READER_BOUND`]. A reader that never parks properly can hold the queue's lock against the
/// owner, so the owner is the thread a hang is observed from, not the test's own.
pub(super) fn on_owner_thread<T: Send + 'static>(
    what: &str,
    scenario: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (sender, answer) = std::sync::mpsc::channel();
    let owner = std::thread::spawn(move || {
        let _ = sender.send(scenario());
    });
    match answer.recv_timeout(READER_BOUND) {
        Ok(answered) => answered,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("{what} hung"),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => match owner.join() {
            Err(payload) => std::panic::resume_unwind(payload),
            Ok(()) => panic!("{what} answered nothing"),
        },
    }
}

/// A read parked on the queue gets what the owner publishes next, promptly: the push wakes it,
/// for a finite deadline and for one past the clock's range (the untimed wait).
#[test]
fn a_parked_read_gets_the_event_the_owner_publishes_next() {
    use std::time::Duration;
    for timeout in [Duration::from_secs(30), Duration::MAX] {
        let (event, elapsed) = on_owner_thread(&format!("the read of {timeout:?}"), move || {
            let (ui_runtime, window, mut sink) = shown();
            let stream = subscribe_to(&ui_runtime, &window, &[EventName::WindowFrame]);
            let answer = read_on_thread(stream, timeout);
            let_the_reader_park();

            tap(&ui_runtime, &window);
            frame(&ui_runtime, &mut sink);

            answer.recv().expect("the reader answers")
        });
        assert!(
            matches!(event, Some(Event::WindowFrame(_))),
            "the read of {timeout:?} got {event:?}"
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "the read of {timeout:?} woke only after {elapsed:?}"
        );
    }
}

/// A read parked on the queue sees the window close promptly: the last window event, then the
/// end of the stream.
#[test]
fn a_parked_read_sees_the_window_close() {
    use std::time::Duration;
    for timeout in [Duration::from_secs(30), Duration::MAX] {
        let (last, end, elapsed) =
            on_owner_thread(&format!("the read of {timeout:?}"), move || {
                let mut ui_runtime = UiRuntime::for_test();
                let second = ui_runtime.install_second_presentation_for_test();
                let window = ui_runtime
                    .leased_window(second)
                    .expect("the ui_runtime hosts the second presentation");
                let stream = subscribe_to(&ui_runtime, &window, &[EventName::WindowClosed]);
                let (sender, answer) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let started = std::time::Instant::now();
                    let last = stream.stream().recv_timeout(timeout);
                    let end = stream.stream().recv_timeout(timeout);
                    let _ = sender.send((last, end, started.elapsed()));
                });
                let_the_reader_park();

                assert!(ui_runtime.close_presentation_entered(second));

                answer.recv().expect("the reader answers")
            });
        assert!(
            matches!(last, Some(Event::WindowClosed(_))),
            "the read of {timeout:?} got {last:?} first"
        );
        assert!(end.is_none(), "the stream ended: {end:?}");
        assert!(
            elapsed < Duration::from_secs(10),
            "the read of {timeout:?} woke only after {elapsed:?}"
        );
    }
}

/// A read with a finite deadline and nothing queued gives up at the deadline, not before and
/// not never.
#[test]
fn a_read_with_nothing_queued_returns_none_at_its_deadline() {
    use std::time::Duration;
    let (ui_runtime, window, _sink) = shown();
    let stream = subscribe_to(&ui_runtime, &window, &[EventName::WindowFrame]);
    let answer = read_on_thread(stream, Duration::from_millis(50));

    let answered = answer.recv_timeout(READER_BOUND);
    assert!(answered.is_ok(), "the read never reached its deadline");
    let (event, elapsed) = answered.expect("the check above answered");
    assert!(event.is_none(), "nothing was queued: {event:?}");
    assert!(
        elapsed >= Duration::from_millis(50),
        "the read gave up early, after {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "the read gave up late, after {elapsed:?}"
    );
}

/// A read of the tree names the revision its event told, so a client knows whether what it read
/// is still what the window shows.
#[test]
fn a_read_names_the_revision_the_window_told_of() {
    let (ui_runtime, window, mut sink) = shown();
    let stream = subscribe(&ui_runtime, &window, &[EventName::WindowSnapshotChanged])
        .expect("a window tells of its trees");
    let before = read(&ui_runtime, &window).revision;

    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut sink);
    let told = drain(&stream);
    let [Event::WindowSnapshotChanged(told)] = told.as_slice() else {
        panic!("one new tree is told: {told:?}");
    };
    let after = read(&ui_runtime, &window).revision;
    assert_eq!(after, Some(told.revision));
    assert!(before.is_some() && before < after, "{before:?}, {after:?}");
}

/// A subscription alone keeps the window collecting what is said, once its client let go of the
/// window.
#[test]
fn an_announcement_reaches_a_subscriber_that_holds_no_window() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = window.into_lease();
    subscribe_through(&ui_runtime, &lease, &[EventName::WindowAnnouncementAdded])
        .expect("a window tells of its announcements");
    frame(&ui_runtime, &mut sink);
    say(&ui_runtime, "Saved");
    frame(&ui_runtime, &mut sink);
    assert_eq!(said(&drain(&lease)), [(1, "Saved")]);
}

/// A sink that presents each frame, counts its raster as a backend does, and answers each
/// frame's GPU time once the next one was handed over, as a GPU does.
#[derive(Default)]
struct CountingSink {
    epochs: Vec<FrameEpoch>,
    answered: usize,
}

impl FrameSink for CountingSink {
    fn surface_size(&mut self) -> (u32, u32) {
        (800, 600)
    }

    fn submit(&mut self, epoch: FrameEpoch, _: flui_layer::ScenePublication) -> SubmitVerdict {
        self.epochs.push(epoch);
        SubmitVerdict::Presented
    }

    fn take_raster_counters(&mut self) -> Option<flui_foundation::RasterCounters> {
        let mut counted = flui_foundation::RasterCounters::default();
        counted.raster_cpu_us = 900;
        counted.inbox_wait_us = 40;
        counted.phases.record = flui_foundation::PhaseTime::Micros(500);
        counted.phases.present = flui_foundation::PhaseTime::Micros(300);
        counted.pipeline_builds = u32::try_from(self.epochs.len()).expect("a few frames");
        counted.memory.pinned = 1_000;
        counted.memory.cache = 200;
        counted.memory.transient = 30;
        counted.memory.retained = 4;
        counted.memory.budget = 1 << 20;
        Some(counted)
    }

    fn take_gpu_times(&mut self, into: &mut Vec<flui_foundation::GpuFrameTime>) {
        let finished = self.epochs.len().saturating_sub(1);
        for (place, &epoch) in self.epochs[..finished]
            .iter()
            .enumerate()
            .skip(self.answered)
        {
            let took = Duration::from_micros(250 * (place as u64 + 1));
            into.push(flui_foundation::GpuFrameTime::new(epoch, took));
        }
        self.answered = finished;
    }
}

/// One frame of `ui_runtime` into `sink`.
fn counted_frame(ui_runtime: &UiRuntime, window: &LeasedWindow, sink: &mut CountingSink) {
    tap(ui_runtime, window);
    let now = flui_scheduler::Instant::now();
    let _presented = ui_runtime
        .enter(|ui_runtime| ui_runtime.drive_frame(now, || {}, || ui_runtime.render_frame(sink)));
}

/// A frame says what its raster took where the backend counts it: the whole, the wait, the steps
/// it ran and no other, the pipelines built for it and the engine's memory after it.
#[test]
fn a_frame_says_what_its_raster_took() {
    let (ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let mut sink = CountingSink::default();
    counted_frame(&ui_runtime, &window, &mut sink);
    let raster = told(&stream).raster.expect("the backend counted it");
    assert_eq!((raster.took_us, raster.waited_us), (900, 40));
    assert_eq!(
        raster.steps.named(),
        [
            ("plan", None),
            ("record", Some(500)),
            ("lower", None),
            ("replay", None),
            ("blit", None),
            ("overlay", None),
            ("submit", None),
            ("present", Some(300)),
        ]
    );
    assert_eq!(raster.pipelines_built, 1);
    assert!(raster.built_pipelines());
    assert_eq!(raster.gpu_memory_bytes, Some(1_234));

    // A sink that counts nothing leaves the frame without one.
    tap(&ui_runtime, &window);
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    assert_eq!(told(&stream).raster, None);
}

/// The GPU answers after a frame was told, and the window reads its answers once a frame's verdict
/// is in, so a frame's time comes with the event of a later frame under its own number, each time
/// once and in the frames' order.
#[test]
fn a_frames_gpu_time_is_told_with_a_later_frame() {
    let (ui_runtime, window, _sink) = shown();
    let stream =
        subscribe(&ui_runtime, &window, &[EventName::WindowFrame]).expect("the window admits it");
    let mut sink = CountingSink::default();
    let mut frames = Vec::new();
    for _ in 0..4 {
        counted_frame(&ui_runtime, &window, &mut sink);
        frames.push(told(&stream));
    }
    let timed = |event: &FrameEvent| event.gpu.map(|gpu| (gpu.frame, gpu.took_us));
    assert_eq!(timed(&frames[0]), None, "the GPU has answered for no frame");
    assert_eq!(
        timed(&frames[1]),
        None,
        "its answer was read after the event"
    );
    assert_eq!(timed(&frames[2]), Some((frames[0].frame, 250)));
    assert_eq!(timed(&frames[3]), Some((frames[1].frame, 500)));
}
