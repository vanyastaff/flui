//! Settledness has one owner, the host that runs the turns (ADR-0400 §3): the runtime answers
//! a parked wait from the list its host hands it after a turn, and from its own half alone, never
//! idle, where its host composes none.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_foundation::panic::payload_text;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::testing::{CountingWaker, panicking_waker};
use flui_foundation::trail::Trail;
use flui_foundation::{ManualClock, MonotonicClock};
use flui_platform::{MotionPreference, PlatformWindow, SystemPreferences};
use flui_protocol::method::{WaitFrames, WaitSettled, WaitUntil};
use flui_protocol::wait::{
    ClearedBy, Condition, FramesParams, SettleScope, SettledParams, UnsettledReason, WaitEnd,
    WaitOutcome, WaitParams,
};
use flui_protocol::{input::InputCount, input::InputKind, locator::Locator, tree::WindowId};
use flui_runtime::dev_agent::{AgentWindowSource, DevAgentHost};
use flui_runtime::owner::{OwnerEffects, OwnerHost, RecoveryState, RuntimeOperation};
use flui_runtime::presentation::PresentationWindow;
use flui_runtime::pump::SampledClock;
use flui_runtime::settledness::{HostHalf, TURNS_AT_ONE_INSTANT, Unsettled};
use flui_runtime::sink::{FrameSettlement, FrameSink, Settled, SubmitVerdict};
use flui_runtime::ui_runtime::{RuntimeHostServices, TurnDue, UiRuntime};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::dev_agent::{AgentAnswer, AgentWindow, DevAgentHook};

/// A sink that shows every frame.
struct Shown;

impl FrameSink for Shown {
    fn surface_size(&mut self) -> (u32, u32) {
        (40, 40)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        SubmitVerdict::Presented
    }
}

/// A hook that serves and keeps nothing: the host vends the window itself.
struct Serving;

impl DevAgentHook for Serving {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, _window: AgentWindow) {}
}

/// Keeps every window the host hands it.
struct Windows(Arc<CrossThreadMutex<Vec<AgentWindow>>>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        self.0.lock().push(window);
    }
}

/// What a host keeps while its runtime runs: the agent's hooks, and the window, which a
/// presentation holds only weakly.
struct Held(
    #[expect(dead_code, reason = "kept alive, never read")] DevAgentHost,
    #[expect(dead_code, reason = "kept alive, never read")] Rc<dyn PlatformWindow>,
);

/// A runtime on `clock` with a still root mounted and no frame run yet, built as a host that
/// composes its half (`composes`) or not, and the agent window of its presentation.
/// The window a serving hook was vended and the driver lease every call goes through
/// (ADR-0421 §1).
struct Leased {
    lease: flui_view::dev_agent::WindowLease,
    window: AgentWindow,
}

impl Leased {
    /// `window`'s driver lease, delivered by one drain of `runtime`.
    fn open(runtime: &UiRuntime, window: AgentWindow) -> Self {
        let mut asked = window
            .lease(flui_protocol::session::ClientRole::Driver)
            .expect("the inbox has room");
        let _report = runtime.drain_commands();
        let lease = asked
            .try_take()
            .expect("the drain delivers the lease")
            .expect("the window admits a driver lease");
        Self { lease, window }
    }

    fn id(&self) -> flui_protocol::tree::WindowId {
        self.window.id()
    }
}

impl std::ops::Deref for Leased {
    type Target = flui_view::dev_agent::WindowLease;

    fn deref(&self) -> &Self::Target {
        &self.lease
    }
}

fn mounted_runtime(clock: &ManualClock, composes: bool) -> (UiRuntime, Held, Leased) {
    mounted_runtime_waking(clock, composes, Arc::new(|| {}))
}

/// [`mounted_runtime`] whose host wake is `wake`.
fn mounted_runtime_waking(
    clock: &ManualClock,
    composes: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> (UiRuntime, Held, Leased) {
    mounted_runtime_built(clock, wake, move |services| {
        if composes {
            services.composes_host_half()
        } else {
            services
        }
    })
}

/// [`mounted_runtime`] whose host wake is `wake` and whose services `configure` finishes.
fn mounted_runtime_built(
    clock: &ManualClock,
    wake: Arc<dyn Fn() + Send + Sync>,
    configure: impl for<'a> FnOnce(RuntimeHostServices<'a>) -> RuntimeHostServices<'a>,
) -> (UiRuntime, Held, Leased) {
    let fonts = flui_painting::FontCollection::new();
    let services = configure(RuntimeHostServices::new(
        wake,
        Arc::new(AtomicBool::new(false)),
        &fonts,
        flui_scheduler::ClockSource::Manual(clock.clone()),
    ));
    // The headless host's window answers what a runtime asks of its window (its gesture
    // geometry among it), so a still root leaves nothing armed.
    let platform_window: Rc<dyn PlatformWindow> = Rc::new(HeadlessWindow::new(40, 40));
    let window = PresentationWindow::new(Rc::clone(&platform_window), None)
        .with_gesture_profiles(flui_interaction::gesture::GestureSettings::default());
    let runtime = UiRuntime::try_new(window, 1.0, services).expect("a manual-clock runtime");
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::square(10.0))
        .expect("the root mounts");
    let agent = DevAgentHost::attach(
        AgentWindowSource::dev_agent(),
        Trail::new(),
        [Box::new(Serving) as _],
    );
    let window = agent
        .vend(&runtime, runtime.presentation_id())
        .expect("a serving hook is vended the window");
    let window = Leased::open(&runtime, window);
    (runtime, Held(agent, platform_window), window)
}

/// [`mounted_runtime`], run until its half lists nothing.
fn idle_runtime(clock: &ManualClock, composes: bool) -> (UiRuntime, Held, Leased) {
    run_until_idle(clock, mounted_runtime(clock, composes))
}

/// Runs `mounted`'s turns at each wake until its half lists nothing.
fn run_until_idle(
    clock: &ManualClock,
    mounted: (UiRuntime, Held, Leased),
) -> (UiRuntime, Held, Leased) {
    let (mut runtime, held, window) = mounted;
    // Run turns at each wake until nothing is listed, as a host's loop does.
    let mut half = Unsettled::new(clock.now());
    for _ in 0..16 {
        let next = half.wake().map_or(Duration::from_millis(16), |wake| {
            wake.saturating_duration_since(clock.now())
        });
        clock.advance(next);
        let _ = runtime.pump(&mut SampledClock(clock.now()), &mut Shown);
        half = Unsettled::new(clock.now());
        runtime.unsettled(&mut half);
        if half.is_empty() {
            break;
        }
    }
    assert!(
        half.is_empty(),
        "a still root leaves the runtime idle within a few frames: {:?}",
        half.causes().collect::<Vec<_>>()
    );
    (runtime, held, window)
}

fn wait_until(window: &Leased, condition: Condition, timeout_ms: u64) -> AgentAnswer<WaitOutcome> {
    window
        .call::<WaitUntil>(WaitParams::new(window.id(), condition).timeout_ms(timeout_ms))
        .expect("the inbox has room")
}

/// `wait.settled` on `window`, holding out at most `timeout_ms`; the protocol gives the
/// parameters no constructor, so they are read as a client writes them.
fn settled_params(window: WindowId, timeout_ms: u64) -> SettledParams {
    serde_json::from_value(serde_json::json!({ "window": window, "timeout_ms": timeout_ms }))
        .expect("the parameters a client writes")
}

/// `wait.frames` on `window` for `frames` frames, holding out at most `timeout_ms`.
fn frames_params(window: WindowId, frames: u32, timeout_ms: u64) -> FramesParams {
    serde_json::from_value(serde_json::json!({
        "window": window,
        "frames": frames,
        "timeout_ms": timeout_ms,
    }))
    .expect("the parameters a client writes")
}

fn missing() -> Condition {
    Condition::Appears(Locator::named("Missing"))
}

/// A false wait on an idle application: a host that composes its half and lists nothing but
/// what the test discharges ends it idle at once; the same state answered from the runtime's half
/// alone (`Absent`), or with a cause something outside answers, keeps it parked to its deadline,
/// where it ends unsatisfied with the scope it counted.
///
/// Fails if an `Absent` half or an `Outside` cause counted toward the idle end: either wait ends
/// idle at the first answer.
#[test]
fn only_a_complete_half_of_test_causes_ends_a_wait_idle() {
    let clock = ManualClock::new();
    let (mut runtime, _agent, window) = idle_runtime(&clock, true);
    let now = clock.now();
    let mut held = Unsettled::new(now);
    held.test(UnsettledReason::Background, None);
    let mut outside = Unsettled::new(now);
    outside.outside(UnsettledReason::Background, None);

    struct Row {
        name: &'static str,
        half: Option<Unsettled>,
        idle: bool,
    }
    let rows = [
        Row {
            name: "complete, nothing listed",
            half: Some(Unsettled::new(now)),
            idle: true,
        },
        Row {
            name: "complete, held work",
            half: Some(held),
            idle: true,
        },
        Row {
            name: "complete, a reply outside",
            half: Some(outside),
            idle: false,
        },
        Row {
            name: "absent",
            half: None,
            idle: false,
        },
    ];
    for row in rows {
        let mut reply = wait_until(&window, missing(), 50);
        let _ = runtime.drain_owner_inbox();
        assert!(
            reply.try_take().is_none(),
            "{}: a composing host's turn answers nothing",
            row.name
        );
        let answer = |runtime: &mut UiRuntime| match &row.half {
            Some(half) => runtime.answer_settled(clock.now(), HostHalf::Complete(half)),
            None => runtime.answer_settled(clock.now(), HostHalf::Absent),
        };
        answer(&mut runtime);
        let scope = if row.half.is_some() {
            SettleScope::Complete
        } else {
            SettleScope::RuntimeOnly
        };
        if row.idle {
            let outcome = reply
                .try_take()
                .expect("an idle end answers at once")
                .expect("an answer");
            assert_eq!(outcome.end, WaitEnd::Idle, "{}", row.name);
            assert_eq!(outcome.scope, scope, "{}", row.name);
            continue;
        }
        assert!(
            reply.try_take().is_none(),
            "{}: never idle, the wait holds out",
            row.name
        );
        clock.advance(Duration::from_millis(50));
        answer(&mut runtime);
        let outcome = reply
            .try_take()
            .expect("its deadline answers")
            .expect("an answer");
        assert_eq!(outcome.end, WaitEnd::Unsatisfied, "{}", row.name);
        assert_eq!(outcome.scope, scope, "{}", row.name);
    }
}

/// A wait for input holds out where nothing is left that the application could do: another program
/// sends it.
#[test]
fn a_wait_for_input_is_never_idle() {
    let clock = ManualClock::new();
    let (mut runtime, _agent, window) = idle_runtime(&clock, true);
    let press = Condition::Input(InputCount::new(InputKind::PointerDown, 1));
    let mut reply = wait_until(&window, press, 50);
    let _ = runtime.drain_owner_inbox();
    let nothing = Unsettled::new(clock.now());
    runtime.answer_settled(clock.now(), HostHalf::Complete(&nothing));
    assert!(reply.try_take().is_none(), "the wait holds out");
    clock.advance(Duration::from_millis(50));
    runtime.answer_settled(clock.now(), HostHalf::Complete(&nothing));
    let outcome = reply
        .try_take()
        .expect("its deadline answers")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
}

/// A runtime whose host composes no half answers its settled waits itself at the end of each
/// turn, from its own half: never idle, and saying so, as does a wait answered at the frame
/// that makes it hold.
///
/// Fails against a runtime that answers nothing where its host composes no half (the wait is
/// never answered), or that answers it, or a wait that holds at a frame, with the host's scope.
#[test]
fn a_runtime_whose_host_composes_no_half_answers_runtime_only_and_never_idle() {
    let clock = ManualClock::new();
    let (mut runtime, _agent, window) = idle_runtime(&clock, false);
    let mut settled = window
        .call::<WaitSettled>(settled_params(window.id(), 1_000))
        .expect("the inbox has room");
    let mut false_wait = wait_until(&window, missing(), 30);
    let _ = runtime.drain_owner_inbox();

    let outcome = settled
        .try_take()
        .expect("its turn answered it")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.scope, SettleScope::RuntimeOnly);
    assert!(
        false_wait.try_take().is_none(),
        "an idle runtime alone is no idle end"
    );

    clock.advance(Duration::from_millis(30));
    let _ = runtime.drain_owner_inbox();
    let outcome = false_wait
        .try_take()
        .expect("its deadline answered")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
    assert_eq!(outcome.scope, SettleScope::RuntimeOnly);

    // A wait that holds at a frame, without reading settledness, says so too.
    let mut frames = window
        .call::<WaitFrames>(frames_params(window.id(), 1, 1_000))
        .expect("the inbox has room");
    let _ = runtime.drain_owner_inbox();
    clock.advance(Duration::from_millis(16));
    let _ = runtime.pump(&mut SampledClock(clock.now()), &mut Shown);
    let outcome = frames
        .try_take()
        .expect("the frame it counted answered it")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.scope, SettleScope::RuntimeOnly);
}

/// A timer the host lists as due at the instant it is served, after every turn, keeps the clock
/// from moving: the wait ends unsatisfied after the turn bound, naming the causes a turn then
/// serves (the timer and the next turn's redraw, not a later step or held work). The bound
/// counts passes at one instant: a pass at a later instant counts from one again, so passes
/// spread over time never end a wait.
///
/// Fails without the bound (the wait stays parked however many turns run at one instant), or
/// with a count that never restarts (the pass at the later instant ends the wait).
#[test]
fn a_timer_that_re_arms_at_the_same_instant_ends_the_wait_after_the_turn_bound() {
    struct Row {
        name: &'static str,
        /// Whether the clock moves before the pass that would reach the bound.
        moves: bool,
    }
    // The timer is due at `now` and the redraw is the next turn's; the scenario's step is not
    // due, and held work is no turn's.
    let listed_at = |now| {
        let mut listed = Unsettled::new(now);
        listed.deadline(UnsettledReason::Timer, None, now);
        listed.deadline(
            UnsettledReason::ScenarioStep,
            None,
            now + Duration::from_secs(1),
        );
        listed.next_frame(UnsettledReason::NeedsRedraw, None);
        listed.test(UnsettledReason::Background, None);
        listed
    };
    let rows = [
        Row {
            name: "every pass at one instant",
            moves: false,
        },
        Row {
            name: "the last pass at a later instant",
            moves: true,
        },
    ];
    for row in rows {
        let clock = ManualClock::new();
        let (mut runtime, _agent, window) = idle_runtime(&clock, true);
        let mut reply = wait_until(&window, missing(), 60_000);
        let _ = runtime.drain_owner_inbox();
        let now = clock.now();
        let listed = listed_at(now);
        for _ in 1..TURNS_AT_ONE_INSTANT {
            runtime.answer_settled(now, HostHalf::Complete(&listed));
        }
        assert!(
            reply.try_take().is_none(),
            "{}: one turn short of the bound, the wait holds out",
            row.name
        );
        if row.moves {
            clock.advance(Duration::from_millis(1));
            let later = clock.now();
            runtime.answer_settled(later, HostHalf::Complete(&listed_at(later)));
            assert!(
                reply.try_take().is_none(),
                "{}: a pass at a later instant counts from one again",
                row.name
            );
            continue;
        }
        runtime.answer_settled(now, HostHalf::Complete(&listed));
        let outcome = reply
            .try_take()
            .expect("the bound answered")
            .expect("an answer");
        assert_eq!(outcome.end, WaitEnd::Unsatisfied, "{}", row.name);
        let named: Vec<_> = outcome
            .unsettled
            .iter()
            .map(|cause| (cause.reason, cause.cleared_by))
            .collect();
        assert_eq!(
            named,
            [
                (UnsettledReason::Timer, ClearedBy::Deadline),
                (UnsettledReason::NeedsRedraw, ClearedBy::NextFrame)
            ],
            "{}: the causes a turn at that instant serves, not the later step or held work",
            row.name
        );
    }
}

/// One served answer per method the runtime answers since it owns settledness: `wait.settled`
/// and `wait.frames`, on the headless host, which composes its half.
///
/// Fails while either method is `not_supported`, or against a host whose answers count the
/// runtime's half alone.
#[test]
fn the_headless_host_answers_wait_settled_and_wait_frames_with_both_halves() {
    let windows = Arc::new(CrossThreadMutex::new(Vec::new()));
    let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40)).with_dev_agent(&mut agent);
    host.attach(&flui_widgets::SizedBox::square(10.0))
        .expect("the root mounts");
    host.pump_until_settled(Duration::from_millis(16), 8)
        .expect("a still root settles");
    let window = windows
        .lock()
        .pop()
        .expect("the host handed the agent its window");

    let lease = host
        .lease(&window, flui_protocol::session::ClientRole::Driver)
        .expect("the window admits a driver lease");
    let mut settled = lease
        .call::<WaitSettled>(settled_params(window.id(), 1_000))
        .expect("the inbox has room");
    let outcome = host
        .run_until_answered(
            &mut settled,
            Duration::from_millis(16),
            Duration::from_secs(1),
        )
        .expect("answered")
        .expect("served");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.scope, SettleScope::Complete);

    let mut frames = lease
        .call::<WaitFrames>(frames_params(window.id(), 2, 1_000))
        .expect("the inbox has room");
    let outcome = host
        .run_until_answered(
            &mut frames,
            Duration::from_millis(16),
            Duration::from_secs(1),
        )
        .expect("answered")
        .expect("served");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.frames, 2, "the frames presented after the request");
    assert_eq!(outcome.scope, SettleScope::Complete);
}

/// A sink that queues every frame and keeps its epoch, as a host with a raster thread does.
#[derive(Default)]
struct Queueing(Vec<flui_foundation::FrameEpoch>);

impl FrameSink for Queueing {
    fn surface_size(&mut self) -> (u32, u32) {
        (40, 40)
    }

    fn submit(
        &mut self,
        epoch: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> SubmitVerdict {
        self.0.push(epoch);
        SubmitVerdict::Queued
    }
}

/// A queued frame settles by a call outside any turn, as a native runner's raster side makes
/// it. The settlement discharges the last cause, the frame in flight, and no turn follows it:
/// on a host that composes no half the settled wait is answered there, not at its own deadline.
///
/// Fails while only the end of a turn answers from the runtime's half.
#[test]
fn a_queued_frame_s_settlement_answers_a_settled_wait_with_no_turn_after_it() {
    let clock = ManualClock::new();
    let (mut runtime, _held, window) = mounted_runtime(&clock, false);
    let address = flui_foundation::PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };
    let mut settled = wait_until(&window, Condition::Settled, 30_000);
    let mut sink = Queueing::default();

    // Turns at each wake, every queued frame settled after its turn, until nothing is listed.
    let mut emptied_by_a_settlement = false;
    let mut half = Unsettled::new(clock.now());
    for _ in 0..16 {
        let next = half.wake().map_or(Duration::from_millis(16), |wake| {
            wake.saturating_duration_since(clock.now())
        });
        clock.advance(next);
        let _ = runtime.pump(&mut SampledClock(clock.now()), &mut sink);
        let mut after_turn = Unsettled::new(clock.now());
        runtime.unsettled(&mut after_turn);
        for epoch in sink.0.drain(..) {
            let applied = runtime.settle_frame(FrameSettlement::new(
                address,
                epoch,
                SubmitVerdict::Presented,
            ));
            assert_eq!(applied, Settled::Applied);
        }
        half = Unsettled::new(clock.now());
        runtime.unsettled(&mut half);
        if half.is_empty() {
            emptied_by_a_settlement = !after_turn.is_empty();
            break;
        }
    }
    assert!(
        emptied_by_a_settlement,
        "the last cause was the frame in flight, which its settlement discharged: {:?}",
        half.causes().collect::<Vec<_>>()
    );

    let outcome = settled
        .try_take()
        .expect("the settlement that left nothing in flight answered the wait")
        .expect("a settled window is an answer");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.scope, SettleScope::RuntimeOnly);
}

/// The runtime's half at the clock's reading, each cause with what discharges it and its window.
fn listed(
    runtime: &UiRuntime,
    clock: &ManualClock,
) -> Vec<(UnsettledReason, ClearedBy, Option<WindowId>)> {
    let mut half = Unsettled::new(clock.now());
    runtime.unsettled(&mut half);
    half.causes()
        .map(|cause| (cause.reason, cause.cleared_by, cause.window))
        .collect()
}

/// Whether `listed` names a cause a frame serves: a redraw, a scheduled frame or pending work.
fn names_a_frame(listed: &[(UnsettledReason, ClearedBy, Option<WindowId>)]) -> bool {
    listed.iter().any(|(reason, _, _)| {
        matches!(
            reason,
            UnsettledReason::NeedsRedraw
                | UnsettledReason::FrameScheduled
                | UnsettledReason::PendingWork
        )
    })
}

/// A presentation whose sink holds as many frames as it may is named for no frame: no frame
/// serves its work until the settlement that frees a place, so a redraw asked of it is not the
/// next frame's, and what is listed is the frame in flight's floor, a `Timer` of its window.
///
/// Fails against a list that names each presentation with work for a frame (the redraw is
/// listed as the next frame's, which no frame runs), or that names no window for a
/// presentation's deadline.
#[test]
fn a_presentation_whose_sink_is_full_is_named_for_no_frame() {
    let clock = ManualClock::new();
    let (mut runtime, _held, window) = mounted_runtime(&clock, true);
    let mut sink = Queueing::default();
    clock.advance(Duration::from_millis(16));
    let _ = runtime.pump(&mut SampledClock(clock.now()), &mut sink);
    assert_eq!(sink.0.len(), 1, "the frame is in flight");
    runtime.request_redraw();

    let named = listed(&runtime, &clock);
    assert!(
        !names_a_frame(&named),
        "no frame's cause while the sink is full: {named:?}"
    );
    assert!(
        named.contains(&(
            UnsettledReason::Timer,
            ClearedBy::Deadline,
            Some(window.id())
        )),
        "the in-flight floor, of its window: {named:?}"
    );
}

/// An animation of a presentation whose sink is full waits for the sink: no turn draws its next
/// step, so the loop is not told to run one, and once a frame settles the next turn is a frame.
///
/// Fails against a list that names the ticker for the next turn whatever the sink holds (a loop
/// that sleeps by it never does while the raster side draws).
#[test]
fn an_animation_whose_sink_is_full_waits_for_a_settlement() {
    let clock = ManualClock::new();
    let runtime = &mut crate::owner_publication::runtime_with(
        Arc::new(|| {}),
        flui_scheduler::ClockSource::Manual(clock.clone()),
        |host| host.with_floor_owed(|_| false),
    );
    // The raster side does not move an indicator whose durations the host scales: a ticker does.
    let slowed = MotionPreference::from_duration_scale(2.0).expect("a valid scale");
    runtime.apply_system_preferences_for_test(SystemPreferences::default().with_motion(slowed));
    runtime
        .attach_root_widget(&flui_widgets::ActivityIndicator::new())
        .expect("mount an indicator that turns for ever");
    let mut half = Unsettled::new(clock.now());
    let mut sink = Queueing::default();
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Frame);
    let _ = runtime.pump(&mut SampledClock(clock.now()), &mut sink);
    assert_eq!(sink.0.len(), 1, "the frame is in flight");

    assert_eq!(runtime.turn_due(&mut half), TurnDue::Nothing);
    assert!(
        half.causes()
            .any(|cause| cause.reason == UnsettledReason::Ticker
                && cause.cleared_by == ClearedBy::Outside),
        "the indicator still turns: {half:?}"
    );
    let address = flui_foundation::PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };
    let drawn = FrameSettlement::new(address, sink.0[0], SubmitVerdict::Presented);
    assert_eq!(runtime.settle_frame(drawn), Settled::Applied);
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Frame);
    assert_eq!(half.wake(), Some(clock.now()));
}

/// The in-flight floor of a window counts only where its host owes it, in the runtime's half as
/// in its wake and in the owner registry's: one rule (`RuntimeHostServices::with_floor_owed`)
/// decides all three, so a host whose raster side settled the window's frames hears no `Timer`
/// for a floor nothing wakes for.
///
/// Fails against a half that lists every floor whatever the host owes (the floor of a window it
/// does not owe is listed), or a wake, the runtime's or the registry's (`OwnerStatus::next_wake`),
/// that reads a rule of its own (they disagree).
#[test]
fn a_floor_the_host_does_not_owe_is_neither_listed_nor_woken_for() {
    for owed in [true, false] {
        let clock = ManualClock::new();
        let (mut runtime, _held, window) =
            mounted_runtime_built(&clock, Arc::new(|| {}), move |services| {
                services.composes_host_half().with_floor_owed(move |_| owed)
            });
        let mut sink = Queueing::default();
        clock.advance(Duration::from_millis(16));
        let _ = runtime.pump(&mut SampledClock(clock.now()), &mut sink);
        assert_eq!(sink.0.len(), 1, "the frame is in flight");

        let mut half = Unsettled::new(clock.now());
        runtime.unsettled(&mut half);
        let floor_listed = half.causes().any(|cause| {
            cause.reason == UnsettledReason::Timer && cause.window == Some(window.id())
        });
        assert_eq!(floor_listed, owed, "owed {owed}: {half:?}");
        assert_eq!(
            runtime.next_wake(),
            half.next_deadline(),
            "owed {owed}: the wake reads the rule the half reads"
        );
        let owner = flui_runtime::owner::OwnerHost::new();
        let _address = owner
            .publication(owner.prepare_runtime(runtime))
            .expect("publish runtime")
            .commit();
        assert_eq!(
            owner.next_wake(),
            Ok(half.next_deadline()),
            "owed {owed}: the registry's wake reads the rule its runtime holds"
        );
    }
}

/// A frame the development agent asks of a window drives a frame only while the window can be
/// seen: a `wait.frames` parked on a seen window sets the redraw flag a runner's frame gate reads
/// and wakes the runtime's half at once, as a wake and never a cause; once the window is hidden,
/// the frame the wait asks again at the next turn's end sets neither.
///
/// Fails against a runtime that marks the redraw for a hidden window's agent frame, or wakes for
/// it.
#[test]
fn an_agent_frame_drives_a_frame_only_of_a_window_that_can_be_seen() {
    let clock = ManualClock::new();
    let (mut runtime, _held, window) = idle_runtime(&clock, true);
    let _wait = frames_that_hold_out(&window);
    let turn = |runtime: &mut UiRuntime| {
        clock.advance(Duration::from_millis(16));
        let _ = runtime.pump(&mut SampledClock(clock.now()), &mut Shown);
    };
    // The redraw flag, whether the half wakes at once, and the causes it lists.
    let asked = |runtime: &UiRuntime| {
        let mut half = Unsettled::new(clock.now());
        runtime.unsettled(&mut half);
        (
            runtime.needs_redraw(),
            half.wake() == Some(clock.now()),
            half.causes().count(),
        )
    };
    turn(&mut runtime);
    assert_eq!(
        asked(&runtime),
        (true, true, 0),
        "seen: the wait's frame is asked, as a wake"
    );

    runtime.update_window_visibility(runtime.presentation_id(), false);
    runtime.mark_rendered();
    turn(&mut runtime);
    assert_eq!(
        asked(&runtime),
        (false, false, 0),
        "hidden: the wait asks for no frame"
    );
}

/// A presentation whose device rebuild was given up is named for no frame: a redraw asked of it
/// waits for a new rebuild. Pointer motion it receives is still the next frame's, named for its
/// window: every frame flushes every presentation's motion, whatever its device.
///
/// Fails against a list that names each presentation with work for a frame (the redraw is
/// listed as the next frame's, which no frame draws), or that counts motion only where the
/// presentation's frame work is served (the motion is not listed).
#[test]
fn a_presentation_whose_device_was_given_up_is_named_for_no_frame_but_its_motion() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerKind, make_move_event};
    use flui_interaction::ids::InputSurface;
    use flui_platform::PlatformInput;
    use flui_runtime::frame_failure::DeviceRecovery;

    let clock = ManualClock::new();
    let (runtime, _held, window) = run_until_idle(&clock, mounted_runtime(&clock, true));
    runtime.note_primary_device_recovery(Some(DeviceRecovery::Abandoned { attempts: 3 }));
    runtime.request_redraw();
    let named = listed(&runtime, &clock);
    assert!(
        !names_a_frame(&named),
        "no frame's cause while the device is given up: {named:?}"
    );

    let _ = runtime.handle_input_on(
        runtime.presentation_id(),
        InputSurface::Window,
        PlatformInput::Pointer(
            make_move_event(Offset::new(5.0, 5.0), PointerKind::Mouse).expect("move"),
        ),
    );
    let named = listed(&runtime, &clock);
    assert!(
        named.contains(&(
            UnsettledReason::PendingWork,
            ClearedBy::NextFrame,
            Some(window.id())
        )),
        "the motion, of its window: {named:?}"
    );
    assert!(
        !named
            .iter()
            .any(|(reason, _, _)| *reason == UnsettledReason::NeedsRedraw),
        "the redraw the motion asked for waits for a rebuild: {named:?}"
    );
}

/// The payload an agent's waker panics with.
const WAKER_PANIC: &str = "an agent's waker panics";

/// A host wake that panics while `armed` holds, each payload naming its ordinal among the armed
/// calls (`host wake 1`, `host wake 2`, …), which `calls` counts.
fn wake_that_panics_while(
    armed: &Arc<AtomicBool>,
    calls: &Arc<AtomicUsize>,
) -> Arc<dyn Fn() + Send + Sync> {
    let (armed, calls) = (Arc::clone(armed), Arc::clone(calls));
    Arc::new(move || {
        if armed.load(Ordering::SeqCst) {
            let ordinal = calls.fetch_add(1, Ordering::SeqCst) + 1;
            std::panic::panic_any(format!("host wake {ordinal}"));
        }
    })
}

/// A `wait.frames` that holds out: every answer pass that puts it back asks the host for the
/// frames it counts, which wakes the host.
fn frames_that_hold_out(window: &Leased) -> AgentAnswer<WaitOutcome> {
    window
        .call::<WaitFrames>(frames_params(window.id(), 1_000, 60_000))
        .expect("the inbox has room")
}

/// A runtime whose host composes no half answers its settled waits at a turn's end behind the
/// turn's own failure. A reply whose waker panics is answered and fails nothing: the reply
/// contains its waker (ADR-0288 §3). Where the turn failed first (its host wake panicked), that
/// failure continues and the answer pass's own (the wake it asks for the frames a parked
/// `wait.frames` counts) is discarded under containment (ADR-0281). Either way the wait is
/// answered once, nothing is left parked, and the next turn works.
///
/// Fails against a turn end that answers uncontained (the answer pass's later panic replaces the
/// turn's) or that skips the answers once the turn failed (the wait is not answered).
#[test]
fn a_turn_s_end_answers_settled_waits_behind_the_turn_s_first_failure() {
    struct Row {
        name: &'static str,
        turn_fails: bool,
    }
    let rows = [
        Row {
            name: "a reply whose waker panics",
            turn_fails: false,
        },
        Row {
            name: "a turn that failed first",
            turn_fails: true,
        },
    ];
    for row in rows {
        let clock = ManualClock::new();
        let armed = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let (runtime, _held, window) = run_until_idle(
            &clock,
            mounted_runtime_waking(&clock, false, wake_that_panics_while(&armed, &calls)),
        );
        let frames = frames_that_hold_out(&window);
        let _ = runtime.drain_owner_inbox();
        // Parked and past its deadline in one turn: its end answers it.
        let mut until = wait_until(&window, missing(), 0);
        until.register(&panicking_waker(WAKER_PANIC));

        armed.store(row.turn_fails, Ordering::SeqCst);
        let turn = catch_unwind(AssertUnwindSafe(|| runtime.drain_owner_inbox()));
        armed.store(false, Ordering::SeqCst);

        match turn {
            Ok(_) => assert!(
                !row.turn_fails,
                "{}: the turn's failure continues",
                row.name
            ),
            Err(payload) => {
                assert!(
                    row.turn_fails,
                    "{}: a reply's waker fails nothing",
                    row.name
                );
                assert_eq!(
                    payload_text(&*payload),
                    Some("host wake 1"),
                    "{}: the turn's own failure, the first",
                    row.name
                );
                assert!(
                    calls.load(Ordering::SeqCst) >= 2,
                    "{}: the answer pass ran after the failure and woke the host too",
                    row.name
                );
            }
        }
        let outcome = until
            .try_take()
            .expect("the turn's end answered the wait")
            .expect("an answer");
        assert_eq!(outcome.end, WaitEnd::Unsatisfied, "{}", row.name);
        assert_eq!(outcome.scope, SettleScope::RuntimeOnly, "{}", row.name);

        drop(frames);
        let _ = runtime.drain_owner_inbox();
        assert!(
            !runtime.awaits_settled_answer(),
            "{}: no wait is left parked to be answered again",
            row.name
        );
    }
}

/// A queued frame's settlement, outside any turn, answers the settled waits of a runtime whose
/// host composes no half behind the settlement's own failure: a reply whose waker panics fails
/// nothing, and where the settlement's wake for the frame it retries panicked first, that failure
/// continues and the answer pass's later one is discarded. Either way the wait is answered once,
/// nothing is left parked, and the next turn works.
///
/// Fails against a settlement that answers uncontained (the answer pass's later panic replaces
/// the settlement's) or only once its own tail succeeded (the wait is not answered).
#[test]
fn a_settlement_answers_settled_waits_behind_its_own_first_failure() {
    struct Row {
        name: &'static str,
        verdict: SubmitVerdict,
        settlement_fails: bool,
    }
    let rows = [
        Row {
            name: "a reply whose waker panics",
            verdict: SubmitVerdict::Presented,
            settlement_fails: false,
        },
        Row {
            name: "a settlement that failed first",
            verdict: SubmitVerdict::Retry,
            settlement_fails: true,
        },
    ];
    for row in rows {
        let clock = ManualClock::new();
        let armed = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let (mut runtime, _held, window) =
            mounted_runtime_waking(&clock, false, wake_that_panics_while(&armed, &calls));
        let address = flui_foundation::PresentationAddress {
            ui_runtime_id: runtime.id(),
            presentation_id: runtime.presentation_id(),
        };
        let frames = frames_that_hold_out(&window);
        let mut until = wait_until(&window, missing(), 10);
        until.register(&panicking_waker(WAKER_PANIC));
        let mut sink = Queueing::default();
        clock.advance(Duration::from_millis(16));
        let _ = runtime.pump(&mut SampledClock(clock.now()), &mut sink);
        assert!(
            until.try_take().is_none(),
            "{}: the turn ended before the wait's deadline",
            row.name
        );
        let epoch = *sink
            .0
            .last()
            .unwrap_or_else(|| panic!("{}: the turn queued a frame", row.name));

        // The settlement comes past the wait's deadline.
        clock.advance(Duration::from_millis(20));
        armed.store(row.settlement_fails, Ordering::SeqCst);
        let settled = catch_unwind(AssertUnwindSafe(|| {
            runtime.settle_frame(FrameSettlement::new(address, epoch, row.verdict))
        }));
        armed.store(false, Ordering::SeqCst);

        match settled {
            Ok(applied) => {
                assert!(
                    !row.settlement_fails,
                    "{}: the settlement's failure continues",
                    row.name
                );
                assert_eq!(applied, Settled::Applied, "{}", row.name);
            }
            Err(payload) => {
                assert!(
                    row.settlement_fails,
                    "{}: a reply's waker fails nothing",
                    row.name
                );
                assert_eq!(
                    payload_text(&*payload),
                    Some("host wake 1"),
                    "{}: the settlement's own failure, the first",
                    row.name
                );
                assert!(
                    calls.load(Ordering::SeqCst) >= 2,
                    "{}: the answer pass ran after the failure and woke the host too",
                    row.name
                );
            }
        }
        let outcome = until
            .try_take()
            .expect("the settlement answered the wait")
            .expect("an answer");
        assert_eq!(outcome.end, WaitEnd::Unsatisfied, "{}", row.name);

        drop(frames);
        let _ = runtime.drain_owner_inbox();
        assert!(
            !runtime.awaits_settled_answer(),
            "{}: no wait is left parked to be answered again",
            row.name
        );
    }
}

/// A runner's owner: a frame it delivers pumps the runtime at the clock's reading into a sink
/// that shows every frame; it installs nothing and retires nothing. At the end of each frame,
/// still inside the dispatch, it notes whether `answered` was woken.
struct OwnerFrames {
    clock: ManualClock,
    answered: Arc<CountingWaker>,
    answered_inside_a_dispatch: Cell<bool>,
}

impl OwnerEffects for OwnerFrames {
    fn runtime_lifecycle(
        &self,
        _: flui_foundation::UiRuntimeId,
        _: flui_scheduler::AppLifecycleState,
    ) {
    }
    fn runtimes_stopped(&self, _: RecoveryState) {}
    fn retire_host(&self, _: &[flui_foundation::PresentationAddress], _: RecoveryState) {}
    fn commit_install(
        &self,
        _: flui_runtime::owner::InstallToken,
        _: RecoveryState,
    ) -> Option<flui_runtime::owner::InstallInitialization> {
        panic!("no pending install");
    }
    fn finish_install(
        &self,
        _: flui_foundation::PresentationAddress,
        _: flui_runtime::owner::InitializationOutcome,
        _: RecoveryState,
    ) {
    }
    fn cancel_install(&self, _: flui_runtime::owner::InstallToken, _: RecoveryState) {
        panic!("no pending install");
    }
    fn resize_surface(
        &self,
        _: flui_foundation::PresentationAddress,
        _: flui_foundation::geometry::WindowMetrics,
    ) {
    }
    fn frame(&self, _: flui_foundation::PresentationAddress, runtime: &mut UiRuntime) {
        let _ = runtime.pump(&mut SampledClock(self.clock.now()), &mut Shown);
        if self.answered.was_woken() {
            self.answered_inside_a_dispatch.set(true);
        }
    }
    fn retire_presentation(
        &self,
        _: flui_foundation::PresentationAddress,
        _: Option<flui_foundation::PresentationAddress>,
    ) {
    }
    fn after_turn(&self, _: RecoveryState) {}
    fn request_continuation(&self) -> bool {
        true
    }
}

/// On a runner every turn comes through an owner dispatch, which holds the runtime's turn open
/// around its work, so no turn the runtime runs inside it is the outermost: a runtime whose host
/// composes no half answers its settled waits where the dispatch ends. A settled wait is answered
/// once the frames a dispatch delivered leave nothing listed, and a wait that never holds is
/// answered at its deadline by the background turn delivered then. No wait is answered while the
/// dispatch still holds the turn open: the pump inside it ends a turn that is not the outermost.
///
/// Fails against a runtime that answers only where a turn it ran by itself ends (inside a
/// dispatch neither wait is ever answered), or against one that answers where the pump inside
/// the dispatch ends (the settled wait's waker runs inside the frame).
#[test]
fn an_owner_dispatch_answers_the_settled_waits_of_a_host_without_a_half() {
    let clock = ManualClock::new();
    let (runtime, _held, window) = mounted_runtime(&clock, false);
    let owner = OwnerHost::new();
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("the runtime publishes")
        .commit();
    let effects = OwnerFrames {
        clock: clock.clone(),
        answered: CountingWaker::new().shared(),
        answered_inside_a_dispatch: Cell::new(false),
    };
    let mut settled = wait_until(&window, Condition::Settled, 5_000);
    settled.register(&effects.answered.waker());
    let mut never = wait_until(&window, missing(), 200);

    let frames = owner.frame_dispatcher(address).expect("frame authority");
    let mut answered = None;
    for _ in 0..8 {
        clock.advance(Duration::from_millis(16));
        frames
            .deliver(crate::VSYNC, &effects)
            .expect("the owner admits the frame");
        answered = settled.try_take();
        if answered.is_some() {
            break;
        }
    }
    let outcome = answered
        .expect("a frame dispatch's end answered the settled wait")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
    assert_eq!(outcome.scope, SettleScope::RuntimeOnly);
    assert!(
        !effects.answered_inside_a_dispatch.get(),
        "answered where the dispatch ended, not inside its frame"
    );
    assert!(never.try_take().is_none(), "before its deadline");

    clock.advance(Duration::from_millis(200));
    owner
        .runtime_dispatcher(address.ui_runtime_id)
        .expect("runtime authority")
        .deliver(RuntimeOperation::Background, &effects)
        .expect("the owner admits the background turn");
    let outcome = never
        .try_take()
        .expect("the background dispatch's end answered the wait at its deadline")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Unsatisfied);
    assert_eq!(outcome.scope, SettleScope::RuntimeOnly);
}

/// A turn that ends by destroying a removed view is not settled when the destructor asks for a
/// frame: the wait it would have answered holds on until that frame ran.
#[test]
fn a_turn_is_judged_settled_after_its_late_destructors_ran() {
    /// Asks for a frame when it is destroyed.
    struct Asks(flui_scheduler::PostFrameHandle);

    impl Drop for Asks {
        fn drop(&mut self) {
            self.0.schedule_frame().expect("the owner is live");
        }
    }

    #[derive(Clone, flui_view::StatelessView)]
    struct Root {
        _asks: Rc<Asks>,
    }

    impl flui_view::StatelessView for Root {
        fn build(&self, _: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
            flui_widgets::SizedBox::square(10.0)
        }
    }

    let clock = ManualClock::new();
    let (runtime, agent, window) = idle_runtime(&clock, false);
    runtime.enter(|runtime| runtime.widgets().detach_root_widget());
    let root = Root {
        _asks: Rc::new(Asks(runtime.owner_frame().post_frame_handle())),
    };
    runtime.attach_root_widget(&root).expect("the root mounts");
    drop(root);
    let (mut runtime, _agent, window) = run_until_idle(&clock, (runtime, agent, window));

    let mut settled = window
        .call::<WaitSettled>(settled_params(window.id(), 1_000))
        .expect("the inbox has room");
    runtime.enter(|runtime| runtime.widgets().detach_root_widget());
    let mut turn = |settled: &mut AgentAnswer<WaitOutcome>| {
        clock.advance(Duration::from_millis(16));
        let _ = runtime.pump(&mut SampledClock(clock.now()), &mut Shown);
        settled.try_take()
    };
    assert!(
        turn(&mut settled).is_none(),
        "the destructor's frame is still owed"
    );
    let outcome = (0..16)
        .find_map(|_| turn(&mut settled))
        .expect("answered once it ran")
        .expect("an answer");
    assert_eq!(outcome.end, WaitEnd::Satisfied);
}
