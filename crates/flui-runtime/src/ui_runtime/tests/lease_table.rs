//! A window's leases (ADR-0421 §1, §2): one driver and at most seven observers, admitted by
//! delivery, ended in the order of the inbox with a place kept outside its bound, and every
//! hold released in the owner turn that serves the end.

use std::num::NonZeroU32;

use flui_foundation::PresentationId;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::trail::Trail;
use flui_protocol::clock::{ClockParams, ClockRequest};
use flui_protocol::emulation::{EmulatedPreferences, EmulationParams};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::events::{EventFilter, EventName, SubscribeParams, Subscription};
use flui_protocol::input::{ActionSequence, InputParams, InputSource, JournalParams, KeyAction};
use flui_protocol::input_recording::Brightness;
use flui_protocol::method;
use flui_protocol::overlay::{BuildState, BuildStatusParams};
use flui_protocol::perf::PerfStartParams;
use flui_protocol::record::{RecordParams, RecordStopParams, Recording, RecordingNumber};
use flui_protocol::session::ClientRole;
use flui_protocol::tree::WindowId;
use flui_scheduler::{DemandKind, DemandMask};
use flui_view::dev_agent::{AgentAnswer, AgentWindow, WindowLease};
use web_time::Instant;

use super::*;
use crate::ui_runtime::agent_lease::Leases;

/// A runtime showing a box, and its primary window vended to the agent.
fn shown() -> (UiRuntime, AgentWindow) {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let window = ui_runtime
        .dev_agent_window(ui_runtime.presentation_id(), &Trail::new())
        .expect("the runtime hosts its primary presentation");
    (ui_runtime, window)
}

/// A lease on `window` in `role`, delivered by one drain, or the owner's refusal.
fn open(
    ui_runtime: &UiRuntime,
    window: &AgentWindow,
    role: ClientRole,
) -> Result<WindowLease, ErrorObject> {
    let mut asked = window.lease(role)?;
    let _report = ui_runtime.drain_commands();
    asked
        .try_take()
        .expect("the drain answers the lease it was asked for")
}

/// `answer`, answered at one drain.
fn served<T>(ui_runtime: &UiRuntime, mut answer: AgentAnswer<T>) -> Result<T, ErrorObject> {
    let _report = ui_runtime.drain_commands();
    answer.try_take().expect("the drain answers the call")
}

/// What `id`'s lease table reads, through `body`.
fn table<R>(ui_runtime: &UiRuntime, id: PresentationId, body: impl FnOnce(&mut Leases) -> R) -> R {
    let state = ui_runtime
        .presentations
        .get(id)
        .expect("the presentation is open");
    UiRuntime::with_leases(state, body).expect("the window was vended")
}

/// Whether `state`'s clock holds a host's frame demand.
fn host_demand(state: &crate::presentation::PresentationState) -> bool {
    !(state.clock().demand_mask() & DemandMask::from(DemandKind::Host)).is_empty()
}

fn clock_read(window: WindowId) -> ClockParams {
    ClockParams::new(window, ClockRequest::new())
}

fn clock_rate(window: WindowId, rate: f64) -> ClockParams {
    ClockParams::new(window, ClockRequest::new().rate(rate))
}

fn subscribe_frames(window: WindowId) -> SubscribeParams {
    let mut filter = EventFilter::new(EventName::WindowFrame);
    filter.window = Some(window);
    SubscribeParams::new(vec![filter])
}

/// The table admits one driver lease for each window: a second is refused `not_driver` while
/// the first is in the table, and admitted once the first one's end, sent before it, is served
/// in the same turn.
///
/// Fails if the seat is read from anything but the table, in the inbox's order: a count of the
/// leases handed out, or the end served after the open.
#[test]
fn a_second_driver_lease_is_refused_until_the_first_ends() {
    let (ui_runtime, window) = shown();
    let first = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let refused = open(&ui_runtime, &window, ClientRole::Driver).expect_err("the seat is held");
    assert_eq!(refused.code, ErrorCode::NotDriver, "{refused:?}");

    first.end();
    let second = open(&ui_runtime, &window, ClientRole::Driver)
        .expect("the end sent before the open is served before it");
    assert_eq!(second.role(), ClientRole::Driver);
}

/// A window admits seven observers' leases and refuses the eighth `busy`, and its driver's
/// seat is still free: observers cannot take its place.
///
/// Fails if the driver counts against the observers' bound, or observers against the seat.
#[test]
fn a_window_full_of_observers_still_admits_its_driver() {
    let (ui_runtime, window) = shown();
    let observers: Vec<WindowLease> = (0..7)
        .map(|n| {
            open(&ui_runtime, &window, ClientRole::Observer)
                .unwrap_or_else(|refused| panic!("observer {n}: {refused:?}"))
        })
        .collect();
    let refused = open(&ui_runtime, &window, ClientRole::Observer).expect_err("an eighth observer");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    let driver = open(&ui_runtime, &window, ClientRole::Driver)
        .expect("a window full of observers admits its driver");
    assert_eq!(driver.role(), ClientRole::Driver);
    assert_eq!(observers.len(), 7);
}

/// A lease whose asker dropped its answer before the owner's turn is taken out in that turn:
/// the open behind it in the inbox finds the seat free.
///
/// Fails if the owner puts the lease in the table and then drops it without taking it out, so
/// the first driver nobody holds keeps the seat.
#[test]
fn an_open_whose_asker_went_is_not_admitted() {
    let (ui_runtime, window) = shown();
    let gone = window
        .lease(ClientRole::Driver)
        .expect("the inbox has room");
    drop(gone);
    let mut next = window
        .lease(ClientRole::Driver)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    let lease = next
        .try_take()
        .expect("the drain answers the open")
        .expect("the open whose asker went left the seat free");
    assert_eq!(lease.role(), ClientRole::Driver);
    let refused = open(&ui_runtime, &window, ClientRole::Driver)
        .expect_err("the lease delivered holds the seat");
    assert_eq!(refused.code, ErrorCode::NotDriver, "{refused:?}");
}

/// A lease's end goes into the inbox behind every call the lease sent: the call is served,
/// not answered `gone`, and the rate it set is let go by the end in the same turn.
///
/// Fails if the end is served before the calls queued ahead of it, or if it is dropped when the
/// lease ends with calls still queued.
#[test]
fn a_lease_end_runs_after_every_call_the_lease_sent() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let mut paused = lease
        .call::<method::ClockSet>(clock_rate(window.id(), 0.0))
        .expect("the inbox has room");
    lease.end();
    let _report = ui_runtime.drain_commands();
    let state = paused
        .try_take()
        .expect("the call is answered at the drain")
        .expect("the call sent before the end is served");
    assert_eq!(state.rate, 0.0);
    let state = ui_runtime.presentations.get(id).expect("open");
    assert_eq!(state.leased_motion_rate(), None, "the end let the rate go");
    assert!(table(&ui_runtime, id, |leases| leases.is_vacant()));
}

/// The next driver finds nothing its predecessor held: its clock reads the window's own rate
/// and no build status is drawn, though the end and the open were both queued before the
/// owner's turn.
///
/// Fails if the end leaves a hold behind, or if the open is served before the end.
#[test]
fn a_new_driver_finds_nothing_the_last_one_held() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let first = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let paused = first
        .call::<method::ClockSet>(clock_rate(window.id(), 0.25))
        .expect("the inbox has room");
    served(&ui_runtime, paused).expect("the rate is set");
    let shown = first
        .call::<method::OverlayShowBuildStatus>(BuildStatusParams::new(
            window.id(),
            BuildState::Building,
        ))
        .expect("the inbox has room");
    served(&ui_runtime, shown).expect("the status is drawn");

    first.end();
    let mut asked = window
        .lease(ClientRole::Driver)
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    let second = asked
        .try_take()
        .expect("the drain answers the open")
        .expect("the end queued before the open freed the seat");
    let read = second
        .call::<method::ClockSet>(clock_read(window.id()))
        .expect("the inbox has room");
    assert_eq!(served(&ui_runtime, read).expect("read").rate, 1.0);
    let state = ui_runtime.presentations.get(id).expect("open");
    assert!(
        !state.build_banner.is_shown(),
        "no status the last driver drew"
    );
}

/// One end lets go of every kind a lease holds in one owner turn (a key held down, the clock's
/// rate, the build status it drew, the preferences it emulates, its perf span, its recording and its
/// subscription), while the
/// status another window's lease drew stays.
///
/// Fails if a kind is left in the table or the runtime after the turn that served the end.
#[test]
fn a_lease_end_releases_every_hold_in_one_owner_turn() {
    let (mut ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let other_id = ui_runtime.install_second_presentation_for_test();
    let other = ui_runtime
        .dev_agent_window(other_id, &Trail::new())
        .expect("the second presentation is vended");
    let watcher = open(&ui_runtime, &other, ClientRole::Observer).expect("an observer");
    let shown = watcher
        .call::<method::OverlayShowBuildStatus>(BuildStatusParams::new(
            other.id(),
            BuildState::Building,
        ))
        .expect("the inbox has room");
    served(&ui_runtime, shown).expect("the other window draws a status");

    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let at = window.id();
    served(
        &ui_runtime,
        lease
            .call::<method::ClockSet>(clock_rate(at, 0.0))
            .expect("room"),
    )
    .expect("the rate is set");
    served(
        &ui_runtime,
        lease
            .call::<method::OverlayShowBuildStatus>(BuildStatusParams::new(
                at,
                BuildState::Building,
            ))
            .expect("room"),
    )
    .expect("the status is drawn");
    served(
        &ui_runtime,
        lease
            .call::<method::PerfStart>(PerfStartParams::new(at))
            .expect("room"),
    )
    .expect("the span starts");
    let recording: Recording = served(
        &ui_runtime,
        lease
            .call::<method::RecordingStart>(RecordParams::input(Some(at)).beside_calls())
            .expect("room"),
    )
    .expect("the recording starts");
    assert_eq!(recording.window, at);
    served(
        &ui_runtime,
        lease
            .call::<method::EventsSubscribe>(subscribe_frames(at))
            .expect("room"),
    )
    .expect("the subscription is made");
    let dark = EmulatedPreferences::new().brightness(Brightness::Dark);
    served(
        &ui_runtime,
        lease
            .call::<method::EmulationSetPreferences>(EmulationParams::new(at, dark))
            .expect("room"),
    )
    .expect("the window is emulated");
    let pressed = lease
        .call::<method::InputInject>(InputParams::new(
            at,
            ActionSequence::new(vec![InputSource::Keys {
                id: "keyboard".to_owned(),
                actions: vec![KeyAction::Down {
                    key: "Shift".to_owned(),
                }],
            }]),
        ))
        .expect("room");
    let _report = ui_runtime.drain_commands();
    ui_runtime.advance_agent_input(Instant::now());
    drop(pressed);
    {
        let state = ui_runtime.presentations.get(id).expect("open");
        assert!(state.agent_input.borrow().holds_any(), "the key is held");
    }
    assert!(ui_runtime.input_taps().is_recording());

    lease.end();
    let _report = ui_runtime.drain_commands();

    let state = ui_runtime.presentations.get(id).expect("open");
    assert_eq!(
        state.leased_motion_rate(),
        None,
        "the clock runs at its own rate"
    );
    assert!(
        state.emulation.get().is_empty(),
        "the window reads its host again"
    );
    assert!(
        !state.build_banner.is_shown(),
        "the status it drew is cleared"
    );
    assert!(
        table(&ui_runtime, id, |leases| leases.is_vacant()),
        "nothing in the table"
    );
    assert!(
        !ui_runtime.input_taps().is_recording(),
        "its recording's tap is removed"
    );
    assert!(
        !state.agent_input.borrow().holds_any(),
        "the key it held is let go"
    );
    let other_state = ui_runtime.presentations.get(other_id).expect("open");
    assert!(
        other_state.build_banner.is_shown(),
        "the status another lease drew stays"
    );
}

/// The clock a lease paused runs at its own rate once the lease ends, and the end marks the
/// frame demand that runs it: an app the lease left at rate 0 runs again with nobody pumping
/// it.
///
/// Fails if the end restores the rate without asking for a frame.
#[test]
fn the_clock_runs_at_its_own_rate_once_its_lease_ends() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    served(
        &ui_runtime,
        lease
            .call::<method::ClockSet>(clock_rate(window.id(), 0.0))
            .expect("room"),
    )
    .expect("the rate is set");
    let state = ui_runtime.presentations.get(id).expect("open");
    state.clock().clear_demand(DemandKind::Host);
    lease.end();
    let _report = ui_runtime.drain_commands();
    assert_eq!(state.leased_motion_rate(), None);
    assert!(host_demand(state), "the end asked for a frame");
}

/// A driver that sets the clock back to its own rate holds no rate: its end restores none and
/// asks for no frame for it. A driver that never set a rate leaves a rate set apart from the
/// leases alone.
///
/// Fails if a lease's end restores a rate the lease does not hold.
#[test]
fn a_lease_restores_only_the_rate_it_holds() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let state = ui_runtime.presentations.get(id).expect("open");
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    for rate in [0.5, 1.0] {
        served(
            &ui_runtime,
            lease
                .call::<method::ClockSet>(clock_rate(window.id(), rate))
                .expect("room"),
        )
        .expect("the rate is set");
    }
    let _report = ui_runtime.drain_commands();
    state
        .apply_motion(ClockRequest::new().rate(0.25))
        .expect("a rate set apart from the leases");
    state.clock().clear_demand(DemandKind::Host);
    lease.end();
    let _report = ui_runtime.drain_commands();
    assert!(!host_demand(state), "the end restored no rate");
    assert_eq!(
        state
            .leased_motion_rate()
            .map(flui_animation::PlaybackRate::get),
        Some(0.25),
        "a driver that set its rate back leaves the clock's"
    );

    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    lease.end();
    let _report = ui_runtime.drain_commands();
    assert_eq!(
        state
            .leased_motion_rate()
            .map(flui_animation::PlaybackRate::get),
        Some(0.25),
        "a driver that set no rate leaves the clock's"
    );
}

/// The registry a window's tree reads says at once whether a run started now moves with the frame
/// clock: not while a driver holds the motion clock at another rate, nor under reduced motion, nor
/// in a muted subtree.
///
/// Fails if a change of the rate or of the policy does not reach the registry before the next build.
#[test]
fn the_registry_knows_whether_runs_move_with_the_clock() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let state = ui_runtime.presentations.get(id).expect("open");
    let below = flui_animation::AnimationRegistry::new();
    assert!(!below.runs_in_real_time(), "driven by nobody");
    let _seat = state
        .animation_registry()
        .attach_child(&below)
        .expect("a child");
    let real = || below.runs_in_real_time();
    assert!(real(), "as the window begins");

    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    for (rate, moves) in [(0.0, false), (1.0, true), (0.5, false)] {
        served(
            &ui_runtime,
            lease
                .call::<method::ClockSet>(clock_rate(window.id(), rate))
                .expect("room"),
        )
        .expect("the rate is set");
        assert_eq!(real(), moves, "at {rate}");
    }
    lease.end();
    let _report = ui_runtime.drain_commands();
    assert!(real(), "the lease gave the rate back");

    ui_runtime.set_motion_override(flui_animation::MotionOverride::Reduce);
    assert!(!real(), "reduced");
    ui_runtime.set_motion_override(flui_animation::MotionOverride::Full);
    assert!(real(), "in full");
    state.set_motion_override(flui_animation::MotionOverride::FollowSystem);
    state.set_system_motion(flui_platform::MotionPreference::Reduce);
    assert!(!real(), "reduced by the system");
    state.set_system_motion(flui_platform::MotionPreference::NoPreference);

    state.animation_registry().set_muted(true);
    assert!(!real(), "below a muted registry");
}

/// A motion the raster side draws hears of a clock a driver paused in a frame asked for that alone,
/// and of the rate the lease's end gave back in another: never inside the call or the end, whose
/// other steps a listener that panics would cut.
///
/// Fails if the clock tells whoever listens as it changes, or if a pause asks for no frame.
#[test]
fn a_change_of_pace_is_told_in_a_frame_of_its_own() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let state = ui_runtime.presentations.get(id).expect("open");
    let told = Rc::new(Cell::new(0));
    let _listens = state.animation_registry().listen_pace({
        let told = Rc::clone(&told);
        Rc::new(move || told.set(told.get() + 1))
    });
    let frame = || {
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        (state.registry_driver()).tell_pace_with_recovery(&mut recovery.scope());
        recovery.finish();
        state.clock().clear_demand(DemandKind::Host);
    };
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    frame();
    let before = told.get();
    let paused = clock_rate(window.id(), 0.0);
    let paused = lease.call::<method::ClockSet>(paused).expect("room");
    served(&ui_runtime, paused).expect("paused");
    assert_eq!(told.get(), before, "not in the call");
    assert!(host_demand(state), "a frame is owed for it");
    frame();
    assert_eq!(told.get(), before + 1);

    lease.end();
    let _report = ui_runtime.drain_commands();
    assert_eq!(told.get(), before + 1, "not in the end");
    assert!(host_demand(state), "a frame is owed for it");
    frame();
    assert_eq!(told.get(), before + 2);
}

/// The end of the lease whose build status the window draws clears it and asks for the frame
/// that draws the window without it.
///
/// Fails if the end clears the status without asking for a frame.
#[test]
fn a_cleared_build_status_asks_for_a_frame() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let state = ui_runtime.presentations.get(id).expect("open");
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    served(
        &ui_runtime,
        lease
            .call::<method::OverlayShowBuildStatus>(BuildStatusParams::new(
                window.id(),
                BuildState::Building,
            ))
            .expect("room"),
    )
    .expect("the status is drawn");
    let _report = ui_runtime.drain_commands();
    state.clock().clear_demand(DemandKind::Host);
    lease.end();
    let _report = ui_runtime.drain_commands();
    assert!(!state.build_banner.is_shown(), "the end cleared the status");
    assert!(host_demand(state), "the end asked for a frame");
}

/// A build status is the window's one report, cleared only by the end of the lease whose
/// report it is: an observer's report outlives the driver's end, and the driver's report, made
/// after it, outlives the observer's.
///
/// Fails if any lease's end clears the status, or if a report does not take it over.
#[test]
fn a_report_takes_the_build_status_from_the_lease_that_held_it() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let report = |lease: &WindowLease| {
        served(
            &ui_runtime,
            lease
                .call::<method::OverlayShowBuildStatus>(BuildStatusParams::new(
                    window.id(),
                    BuildState::Building,
                ))
                .expect("room"),
        )
        .expect("the status is drawn");
    };
    let is_shown = || {
        ui_runtime
            .presentations
            .get(id)
            .expect("open")
            .build_banner
            .is_shown()
    };

    let driver = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let observer = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    report(&driver);
    report(&observer);
    driver.end();
    let _report = ui_runtime.drain_commands();
    assert!(
        is_shown(),
        "the observer's report stays when the driver ends"
    );
    observer.end();
    let _report = ui_runtime.drain_commands();
    assert!(
        !is_shown(),
        "the end of the lease whose report it is clears it"
    );

    let driver = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let observer = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    report(&observer);
    report(&driver);
    observer.end();
    let _report = ui_runtime.drain_commands();
    assert!(
        is_shown(),
        "the driver's later report stays when the observer ends"
    );
    driver.end();
    let _report = ui_runtime.drain_commands();
    assert!(!is_shown());
}

/// Observers' leases hold at most six of a runtime's eight recordings and one lease at most
/// four, so a driver's start always finds a place.
///
/// Fails if the recordings are counted per conversation or per runtime alone.
#[test]
fn observers_hold_six_of_a_runtimes_recordings_and_a_driver_finds_a_place() {
    let (ui_runtime, window) = shown();
    let at = window.id();
    let start = |lease: &WindowLease| {
        served(
            &ui_runtime,
            lease
                .call::<method::RecordingStart>(RecordParams::input(Some(at)))
                .expect("room"),
        )
    };
    let first = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let second = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    for n in 0..4 {
        start(&first).unwrap_or_else(|refused| panic!("recording {n}: {refused:?}"));
    }
    let refused = start(&first).expect_err("a fifth recording of one lease");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    for n in 0..2 {
        start(&second).unwrap_or_else(|refused| panic!("recording {n}: {refused:?}"));
    }
    let refused = start(&second).expect_err("a seventh recording of observers");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");

    let driver = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    start(&driver).expect("the driver finds a place");
    start(&driver).expect("and a second");
    let refused = start(&driver).expect_err("a ninth recording of the runtime");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
}

/// A subscription is one hold of the lease it was asked through: it selects its own window
/// only (a filter naming another window is `invalid_argument`, one naming none selects the
/// lease's window, the app's event beside a window's is `invalid_argument`), its numbers are the
/// window's, one lease holds sixteen before `busy`, and the window 64 over all its leases, past
/// which the caller is refused `busy`, retry `soon`. Unsubscribing lets one go; a number another
/// lease of the window holds, or one ended already, is `unknown_handle`.
///
/// Fails if a subscription is counted anywhere but its lease and its window, or selects another
/// window.
#[test]
fn a_subscription_is_one_hold_of_one_lease() {
    let (ui_runtime, window) = shown();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    // A filter naming another window is refused at the seam, before it is sent.
    let subscribe = |params: SubscribeParams| {
        lease
            .call::<method::EventsSubscribe>(params)
            .and_then(|answer| served(&ui_runtime, answer))
    };

    let elsewhere = WindowId::from_u64(at.as_u64() + 1).expect("another window");
    let refused =
        subscribe(subscribe_frames(elsewhere)).expect_err("a filter naming another window");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
    let mut mixed = subscribe_frames(at);
    mixed.events.extend(subscribe_frames(elsewhere).events);
    let refused = subscribe(mixed).expect_err("its own window's filter, then another's");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");

    let made: Vec<Subscription> = (0..16)
        .map(|n| {
            subscribe(subscribe_frames(at))
                .unwrap_or_else(|refused| panic!("subscription {n}: {refused:?}"))
        })
        .collect();
    assert!(made.iter().all(|made| made.window == Some(at)), "{made:?}");
    let refused = subscribe(subscribe_frames(at)).expect_err("a seventeenth");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");

    // Another lease of the same window does not hold the first one's subscription.
    let foreign = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let refused = served(
        &ui_runtime,
        foreign
            .call::<method::EventsUnsubscribe>(made[0])
            .expect("room"),
    )
    .expect_err("a subscription another lease of the window holds");
    assert_eq!(
        (refused.code, refused.kind, refused.handle.as_deref()),
        (
            ErrorCode::UnknownHandle,
            Some(flui_protocol::error::HandleKind::Subscription),
            Some(made[0].subscription.to_string().as_str()),
        ),
        "{refused:?}"
    );
    foreign.end();

    served(
        &ui_runtime,
        lease
            .call::<method::EventsUnsubscribe>(made[0])
            .expect("room"),
    )
    .expect("the subscription ends");
    let refused = served(
        &ui_runtime,
        lease
            .call::<method::EventsUnsubscribe>(made[0])
            .expect("room"),
    )
    .expect_err("a subscription ended already");
    assert_eq!(
        (refused.code, refused.kind, refused.handle.as_deref()),
        (
            ErrorCode::UnknownHandle,
            Some(flui_protocol::error::HandleKind::Subscription),
            Some(made[0].subscription.to_string().as_str()),
        ),
        "{refused:?}"
    );
    subscribe(subscribe_frames(at)).expect("the place it left");

    // A filter naming no window selects the lease's own.
    let unnamed = SubscribeParams::new(vec![EventFilter::new(EventName::WindowFrame)]);
    let others: Vec<WindowLease> = (0..4)
        .map(|n| {
            open(&ui_runtime, &window, ClientRole::Observer)
                .unwrap_or_else(|refused| panic!("observer {n}: {refused:?}"))
        })
        .collect();
    let resolved = served(
        &ui_runtime,
        others[0]
            .call::<method::EventsSubscribe>(unnamed)
            .expect("room"),
    )
    .expect("a filter naming no window");
    assert_eq!(resolved.window, Some(at), "{resolved:?}");

    // The app's event beside a window's is refused: a subscription selects one or the other.
    let mut reloads = subscribe_frames(at);
    reloads
        .events
        .push(EventFilter::new(EventName::AppReloaded));
    let refused = served(
        &ui_runtime,
        others[0]
            .call::<method::EventsSubscribe>(reloads)
            .expect("room"),
    )
    .expect_err("the app's event beside a window's");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");

    // The window keeps 64 over all its leases: the first lease's 16, then 48 more, then none,
    // and the refused caller is told to come back `soon`.
    let mut held = 17;
    for other in &others[..3] {
        while held < 64 {
            let made = served(
                &ui_runtime,
                other
                    .call::<method::EventsSubscribe>(subscribe_frames(at))
                    .expect("room"),
            );
            if made.is_err() {
                break;
            }
            held += 1;
        }
    }
    assert_eq!(held, 64, "the window's leases hold 64 together");
    let refused = served(
        &ui_runtime,
        others[3]
            .call::<method::EventsSubscribe>(subscribe_frames(at))
            .expect("room"),
    )
    .expect_err("a window at its bound");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    assert_eq!(
        refused.retry,
        flui_protocol::error::Retry::Soon,
        "{refused:?}"
    );
}

/// A stop names the window and the recording's number there, and answers the summary the
/// recording counted as it wrote; a stop naming a number the window never gave is refused
/// `unknown_handle`, naming the recording.
///
/// Fails if a stop is matched to a recording by its number alone, or answers a count of its
/// own.
#[test]
fn a_stop_names_its_window_and_answers_the_taps_summary() {
    let (ui_runtime, window) = shown();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let recording: Recording = served(
        &ui_runtime,
        lease
            .call::<method::RecordingStart>(RecordParams::input(Some(at)))
            .expect("room"),
    )
    .expect("the recording starts");
    assert_eq!(recording.window, at);

    let refused = served(
        &ui_runtime,
        lease
            .call::<method::RecordingStop>(RecordStopParams::new(
                at,
                RecordingNumber::new(NonZeroU32::MAX),
            ))
            .expect("room"),
    )
    .expect_err("a number the window never gave");
    assert_eq!(
        (refused.code, refused.kind, refused.handle.as_deref()),
        (
            ErrorCode::UnknownHandle,
            Some(flui_protocol::error::HandleKind::Recording),
            Some(NonZeroU32::MAX.to_string().as_str()),
        ),
        "{refused:?}"
    );
    for revision in 1..=3 {
        ui_runtime.record_preferences(
            revision,
            std::sync::Arc::new(flui_platform::SystemPreferences::default()),
        );
    }

    let summary = served(
        &ui_runtime,
        lease
            .call::<method::RecordingStop>(RecordStopParams::new(at, recording.recording))
            .expect("room"),
    )
    .expect("the stop names its recording");
    assert!(summary.complete, "{summary:?}");
    assert_eq!(summary.lost_rows, 0, "{summary:?}");
    let mut rows = 0;
    while let Some(event) = lease.stream().try_next() {
        if let flui_protocol::events::Event::RecordingRow(row) = event {
            assert_eq!((row.window, row.recording), (at, recording.recording));
            if !matches!(
                row.row,
                flui_protocol::input_recording::Row::End { .. }
                    | flui_protocol::input_recording::Row::Gap { .. }
            ) {
                rows += 1;
            }
        }
    }
    assert_eq!(
        (summary.rows, rows),
        (3, 3),
        "the summary counts the rows written"
    );
}

/// A runtime keeps an end's place for 256 leases over all its windows: with 256 windows each
/// leased by one driver, a 257th window's lease is refused `busy`, and the inbox still admits its
/// 256 commands, since a lease keeps none of its places.
///
/// Fails if a lease takes one of the inbox's places for its end while it lives, or if the
/// runtime admits more leases than the inbox keeps end places for.
#[test]
fn a_runtime_admits_as_many_leases_as_it_keeps_end_places_for() {
    use crate::ui_runtime::agent_lease::MAX_RUNTIME_LEASES;

    let (mut ui_runtime, window) = shown();
    let mut windows = vec![window];
    for _ in 0..MAX_RUNTIME_LEASES {
        let id = ui_runtime.install_second_presentation_for_test();
        windows.push(
            ui_runtime
                .dev_agent_window(id, &Trail::new())
                .expect("vended"),
        );
    }
    let spare = windows.pop().expect("one window more than the leases");
    let leases: Vec<WindowLease> = windows
        .iter()
        .map(|window| open(&ui_runtime, window, ClientRole::Driver).expect("each seat is free"))
        .collect();
    let refused = open(&ui_runtime, &spare, ClientRole::Driver)
        .expect_err("a lease past the runtime's end places");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    let lease = &leases[0];
    let at = lease.window();
    let mut asked = Vec::new();
    for n in 0..256 {
        asked.push(
            lease
                .call::<method::InputJournal>(JournalParams::new(at))
                .unwrap_or_else(|refused| panic!("command {n}: {refused:?}")),
        );
    }
    let refused = lease
        .call::<method::InputJournal>(JournalParams::new(at))
        .expect_err("the 257th command");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    let _report = ui_runtime.drain_commands();
    for (n, answer) in asked.iter_mut().enumerate() {
        answer
            .try_take()
            .unwrap_or_else(|| panic!("command {n} is answered at the drain"))
            .unwrap_or_else(|refused| panic!("command {n}: {refused:?}"));
    }
    let mut leases = leases;
    assert_eq!(leases.len(), MAX_RUNTIME_LEASES);
    leases.pop().expect("a lease").end();
    let _report = ui_runtime.drain_commands();
    open(&ui_runtime, &spare, ClientRole::Driver).expect("an ended lease gave its end place back");
}

/// A lease's end goes into an inbox whose 256 places are taken, and is served: the end has a
/// place of its own. Once the drain took the ends and the commands, the inbox admits exactly its
/// 256 commands again and refuses the next `busy`.
///
/// Fails if the end takes one of the inbox's places, so a full inbox drops it and the lease
/// keeps the driver's seat, or if the drain gives an end back as a command's place.
#[test]
fn a_lease_end_is_admitted_into_a_full_inbox() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let driver = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let observer = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let at = window.id();
    let mut asked = Vec::new();
    while let Ok(answer) = observer.call::<method::InputJournal>(JournalParams::new(at)) {
        asked.push(answer);
    }
    assert_eq!(asked.len(), 256, "the inbox is full");
    driver.end();
    observer.end();
    let _report = ui_runtime.drain_commands();
    assert!(
        table(&ui_runtime, id, |leases| leases.is_vacant()),
        "both ends were served"
    );
    let sender = ui_runtime.command_sender();
    let kept: Vec<_> = std::iter::from_fn(|| sender.keep_end_place()).collect();
    assert_eq!(
        kept.len(),
        crate::ui_runtime::agent_lease::MAX_RUNTIME_LEASES,
        "the drain that took both ends gave both end places back"
    );
    drop(kept);
    let driver = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free again");
    let mut refilled = Vec::new();
    let refused = loop {
        match driver.call::<method::InputJournal>(JournalParams::new(at)) {
            Ok(answer) => refilled.push(answer),
            Err(refused) => break refused,
        }
    };
    assert_eq!(
        refilled.len(),
        sender.capacity(),
        "the drain gave back each command's place and no end's"
    );
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
}

/// A window's close ends every lease in it before it answers the requests parked on it: when a
/// wait parked on the window is answered `gone`, the lease's stream already holds the recording's
/// `end` row and `window.closed`, and nothing follows them. The runtime's drop, which withdraws
/// each window, keeps the same order.
///
/// Fails if the close, or the runtime's drop, answers a parked request before the leases' streams
/// hold their last lines, so a reader that drains the stream when the answer comes misses them.
#[test]
fn a_close_ends_a_recording_with_its_end_row_and_answers_a_parked_wait() {
    use flui_protocol::events::Event;
    use flui_protocol::input_recording::Row;

    /// Takes what the lease's stream holds at the moment the wait's answer wakes its asker.
    struct ReadsAtAnswer {
        lease: CrossThreadMutex<Option<WindowLease>>,
        read: CrossThreadMutex<Option<Vec<Event>>>,
    }
    impl std::task::Wake for ReadsAtAnswer {
        fn wake(self: std::sync::Arc<Self>) {
            let lease = self.lease.lock();
            let lease = lease.as_ref().expect("the lease is held");
            let mut read = Vec::new();
            while let Some(event) = lease.stream().try_next() {
                read.push(event);
            }
            *self.read.lock() = Some(read);
        }
    }

    for ending in ["close", "runtime drop"] {
        let (mut ui_runtime, _window) = shown();
        let id = ui_runtime.install_second_presentation_for_test();
        let window = ui_runtime
            .dev_agent_window(id, &Trail::new())
            .expect("vended");
        let at = window.id();
        let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
        let recording: Recording = served(
            &ui_runtime,
            lease
                .call::<method::RecordingStart>(RecordParams::input(Some(at)))
                .expect("room"),
        )
        .expect("the recording starts");
        let mut closes = EventFilter::new(EventName::WindowClosed);
        closes.window = Some(at);
        served(
            &ui_runtime,
            lease
                .call::<method::EventsSubscribe>(SubscribeParams::new(vec![closes]))
                .expect("room"),
        )
        .expect("the subscription is made");
        let mut wait = lease
            .call::<method::WaitFrames>(
                serde_json::from_value(serde_json::json!({
                    "window": at,
                    "frames": 1_000_000,
                    "timeout_ms": 60_000,
                }))
                .expect("the parameters a client writes"),
            )
            .expect("room");
        let _report = ui_runtime.drain_commands();
        assert!(wait.try_take().is_none(), "{ending}: the wait is parked");
        while lease.stream().try_next().is_some() {}
        let reader = std::sync::Arc::new(ReadsAtAnswer {
            lease: CrossThreadMutex::new(Some(lease)),
            read: CrossThreadMutex::new(None),
        });
        wait.register(&std::task::Waker::from(std::sync::Arc::clone(&reader)));

        if ending == "close" {
            assert!(
                ui_runtime.close_presentation_entered(id),
                "the window closes"
            );
        } else {
            drop(ui_runtime);
        }
        let parked = wait
            .try_take()
            .unwrap_or_else(|| panic!("{ending}: the wait is answered"))
            .expect_err("a wait on a closed window");
        assert_eq!(parked.code, ErrorCode::Gone, "{ending}: {parked:?}");
        let read = reader
            .read
            .lock()
            .take()
            .unwrap_or_else(|| panic!("{ending}: the answer woke its asker"));
        let ended = read.iter().position(|event| {
            matches!(event, Event::RecordingRow(row)
                if row.recording == recording.recording && matches!(row.row, Row::End { .. }))
        });
        let closed = read
            .iter()
            .position(|event| matches!(event, Event::WindowClosed(_)));
        assert!(
            matches!((ended, closed), (Some(ended), Some(closed)) if ended < closed),
            "{ending}: the end row, then window.closed, were in the stream when the answer \
             came: {read:?}"
        );
        let lease = reader.lease.lock().take().expect("the lease is held");
        assert!(
            lease.stream().try_next().is_none(),
            "{ending}: nothing follows them"
        );
        assert!(lease.stream().is_finished(), "{ending}: the stream ends");
        assert!(lease.is_ended(), "{ending}: the lease ended");
    }
}

/// A runtime's drop withdraws every window before any code of the application runs: a recording
/// on the first window ends with the row queued for it and its `end` row, and the application's
/// tap is offered that row only once the second window is withdrawn too.
///
/// Fails if ending a lease in the withdraw loop delivers the queued rows to every tap, so the
/// application's tap runs while a sibling window still admits calls.
#[test]
fn a_runtime_drop_runs_no_application_tap_before_every_window_is_withdrawn() {
    use flui_protocol::events::Event;
    use flui_protocol::input_recording::Row;

    let (mut ui_runtime, window) = shown();
    let second = ui_runtime.install_second_presentation_for_test();
    let sibling = ui_runtime
        .dev_agent_window(second, &Trail::new())
        .expect("vended");
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let recording: Recording = served(
        &ui_runtime,
        lease
            .call::<method::RecordingStart>(RecordParams::input(Some(window.id())))
            .expect("room"),
    )
    .expect("the recording starts");
    while lease.stream().try_next().is_some() {}

    let sibling_open_at_call = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = std::rc::Rc::clone(&sibling_open_at_call);
    ui_runtime
        .input_taps()
        .install(move |_: &crate::InputRecord| seen.borrow_mut().push(sibling.is_open()))
        .expect("a registration")
        .detach();
    // A row admitted and not yet delivered when the runtime goes.
    ui_runtime
        .input_taps()
        .admit(crate::InputRecord::Preferences(
            crate::input_record::PreferencesRow::new(
                1,
                std::sync::Arc::new(flui_platform::SystemPreferences::default()),
            ),
        ));
    drop(ui_runtime);

    let calls = sibling_open_at_call.borrow().clone();
    assert!(
        !calls.is_empty(),
        "the application's tap was offered the row"
    );
    assert!(
        calls.iter().all(|open| !open),
        "the sibling was withdrawn at each call: {calls:?}"
    );
    let rows: Vec<Row> = std::iter::from_fn(|| lease.stream().try_next())
        .filter_map(|event| match event {
            Event::RecordingRow(row) if row.recording == recording.recording => Some(row.row),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            rows.as_slice(),
            [Row::Preferences(_), Row::End { lost_rows: 0 }]
        ),
        "the recording took its row, then its end row: {rows:?}"
    );
}

/// A `clock.set` is served at the owner's drain and asks for the frame that shows it in that
/// turn: nobody pumps the window for it.
///
/// Fails if a rate the lease sets waits for a frame something else asks for.
#[test]
fn a_clock_set_marks_a_frame_in_the_turn_it_is_served() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let state = ui_runtime.presentations.get(id).expect("open");
    state.clock().clear_demand(DemandKind::Host);
    served(
        &ui_runtime,
        lease
            .call::<method::ClockSet>(clock_rate(window.id(), 0.5))
            .expect("room"),
    )
    .expect("the rate is set");
    assert!(
        host_demand(state),
        "the turn that served it asked for a frame"
    );
}

/// The library's unit tests count what each test thread asks of the heap; a test that reads no
/// count is unaffected.
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

/// Taking a place of the inbox for a command, freeing it unsent, taking the last one, finding
/// none left, and taking a lease's end place each ask nothing of the heap: a place is one
/// compare-and-swap on a count.
///
/// Fails if a place, or an end place, is a value the sender allocates.
#[test]
fn sending_a_command_allocates_nothing_for_its_place() {
    use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

    assert!(CountingAllocator::is_installed(), "the counts are read");
    let (ui_runtime, _window) = shown();
    let sender = ui_runtime.command_sender();
    let capacity = sender.capacity();

    let (counts, place) = HeapCounts::during(|| sender.reserve());
    assert_eq!(counts.allocations, 0, "a place: {counts:?}");
    let (counts, ()) = HeapCounts::during(|| drop(place.expect("the inbox is empty")));
    assert_eq!(counts.allocations, 0, "a place freed unsent: {counts:?}");

    let held: Vec<_> = (1..capacity)
        .map(|n| {
            sender
                .reserve()
                .unwrap_or_else(|| panic!("place {n} of {capacity}"))
        })
        .collect();
    let (counts, (last, none)) = HeapCounts::during(|| (sender.reserve(), sender.reserve()));
    assert_eq!(
        counts.allocations, 0,
        "the last place, then none: {counts:?}"
    );
    assert!(last.is_some(), "the inbox's last place is taken");
    assert!(none.is_none(), "an inbox with every place taken has none");
    drop(last);
    drop(held);
    assert!(sender.reserve().is_some(), "every place came back");

    let (counts, end) = HeapCounts::during(|| sender.keep_end_place());
    assert_eq!(counts.allocations, 0, "an end place kept: {counts:?}");
    let end = end.expect("the runtime keeps no end place yet");
    let (counts, permit) = HeapCounts::during(|| end.take());
    assert_eq!(counts.allocations, 0, "an end place: {counts:?}");
    assert!(permit.is_some(), "the first take gets it");
}

/// Filling the inbox, draining it and filling it again asks nothing of the heap for the
/// commands' room: the channel holds the capacity and every end place from its start.
///
/// Fails if the inbox is a channel that grows, which allocates a block as sends pass its end.
#[test]
fn a_steady_stream_of_commands_allocates_nothing_in_the_inbox() {
    use flui_foundation::testing::heap::HeapCounts;

    let (ui_runtime, _window) = shown();
    let sender = ui_runtime.command_sender();
    let id = ui_runtime.presentation_id();
    for round in 0..4 {
        let (counts, sent) = HeapCounts::during(|| {
            (0..sender.capacity())
                .filter(|_| {
                    sender
                        .enqueue(UiCommand::AssistiveFocus {
                            presentation_id: id,
                            node: None,
                        })
                        .is_ok()
                })
                .count()
        });
        assert_eq!(sent, sender.capacity(), "round {round}: the inbox fills");
        assert_eq!(counts.allocations, 0, "round {round}: {counts:?}");
        let _report = ui_runtime.drain_commands();
    }
}

/// A subscription or a recording refused for its lease's limit spends no number: after the
/// refusals of each, the next subscription is numbered one past the last recording.
///
/// Fails if the number is minted before the limits are checked.
#[test]
fn a_refused_hold_spends_no_number() {
    use crate::ui_runtime::agent_lease::{MAX_LEASE_RECORDINGS, MAX_LEASE_SUBSCRIPTIONS};

    let (ui_runtime, window) = shown();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let subscribe = || {
        served(
            &ui_runtime,
            lease
                .call::<method::EventsSubscribe>(subscribe_frames(at))
                .expect("room"),
        )
    };
    let given: Vec<Subscription> = (0..MAX_LEASE_SUBSCRIPTIONS)
        .map(|n| subscribe().unwrap_or_else(|refused| panic!("subscription {n}: {refused:?}")))
        .collect();
    let unsubscribed = given[given.len() - 1];
    for _ in 0..3 {
        let refused = subscribe().expect_err("past the lease's subscriptions");
        assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    }
    let start = || {
        served(
            &ui_runtime,
            lease
                .call::<method::RecordingStart>(RecordParams::input(Some(at)))
                .expect("room"),
        )
    };
    let recordings: Vec<Recording> = (0..MAX_LEASE_RECORDINGS)
        .map(|n| start().unwrap_or_else(|refused| panic!("recording {n}: {refused:?}")))
        .collect();
    let last = recordings.last().expect("recordings").recording;
    for _ in 0..3 {
        let refused = start().expect_err("past the lease's recordings");
        assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    }
    served(
        &ui_runtime,
        lease
            .call::<method::EventsUnsubscribe>(unsubscribed)
            .expect("room"),
    )
    .expect("the last subscription ends");
    let next = subscribe().expect("a place came back");
    assert_eq!(next.subscription.get(), last.get() + 1, "{next:?}");
}

/// A recording refused because the runtime registers no more input taps spends no number: after
/// three such refusals, the window's first subscription is numbered 1.
///
/// Fails if the recording's number is minted before its tap is known to register.
#[test]
fn a_recording_refused_for_its_tap_spends_no_number() {
    let (ui_runtime, window) = shown();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    ui_runtime.input_taps().exhaust_registrations();
    for n in 0..3 {
        let refused = served(
            &ui_runtime,
            lease
                .call::<method::RecordingStart>(RecordParams::input(Some(at)))
                .expect("room"),
        )
        .expect_err("no tap registers");
        assert!(
            refused.message.contains("input tap"),
            "refusal {n}: {refused:?}"
        );
    }
    let first = served(
        &ui_runtime,
        lease
            .call::<method::EventsSubscribe>(subscribe_frames(at))
            .expect("room"),
    )
    .expect("the subscription is made");
    assert_eq!(first.subscription.get(), 1, "{first:?}");
}

/// A window numbers its recordings and subscriptions below 2^32, so a JSON reader that holds a
/// number as a double reads each exactly: from a mint started one short of its end, the next
/// subscription is numbered `u32::MAX`, and the one after it and a recording are refused `busy`
/// and never to be retried, rather than numbered past it or wrapped to a number given before.
///
/// Fails if the numbers are minted as `u64`, or wrap.
#[test]
fn a_hold_number_is_minted_below_two_to_the_thirty_two() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    table(&ui_runtime, id, |leases| {
        leases.number_after(u64::from(u32::MAX) - 1);
    });
    let subscribe = || {
        served(
            &ui_runtime,
            lease
                .call::<method::EventsSubscribe>(subscribe_frames(at))
                .expect("room"),
        )
    };
    let last = subscribe().expect("the last number");
    assert_eq!(last.subscription.get(), u32::MAX, "{last:?}");
    let refused = subscribe().expect_err("past the last number");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    assert_eq!(
        refused.retry,
        flui_protocol::error::Retry::Never,
        "{refused:?}"
    );
    let refused = served(
        &ui_runtime,
        lease
            .call::<method::RecordingStart>(RecordParams::input(Some(at)))
            .expect("room"),
    )
    .expect_err("a recording past the last number");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    assert_eq!(
        refused.retry,
        flui_protocol::error::Retry::Never,
        "{refused:?}"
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

/// A lease whose window closed holds the last copy of its stream, and with it the reader's
/// waker, whose destructor is the reader's code: dropping the lease destroys it contained, so a
/// lease dropped while its thread unwinds does not abort the process.
///
/// Fails if the stream's waker is destroyed by the lease's drop glue uncontained.
#[test]
fn a_lease_dropped_with_its_readers_waker_lets_no_panic_out() {
    let (mut ui_runtime, _window) = shown();
    let id = ui_runtime.install_second_presentation_for_test();
    let window = ui_runtime
        .dev_agent_window(id, &Trail::new())
        .expect("vended");
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    assert!(
        ui_runtime.close_presentation_entered(id),
        "the window closes"
    );
    assert!(lease.is_ended(), "the close let the owner's copy go");
    let waker = std::task::Waker::from(std::sync::Arc::new(PanicsWhenDropped));
    lease.stream().register(&waker);
    drop(waker);
    let dropped = flui_foundation::panic::catch(move || drop(lease));
    assert!(dropped.is_ok(), "the waker's panic stays in the drop");
}

/// A holder's end answers `gone` every request it parked through the lease and still awaits: a
/// wait, a read of the layer tree parked for the next scene and a scroll act held for its
/// target, and none of them stays parked in the window.
///
/// Fails if a parked request outlives the lease it was asked through: a wait that runs to its
/// deadline, a layer read answered after the end, an act that performs once the seat passed on.
#[test]
fn a_holders_end_answers_every_request_it_parked_gone() {
    let (ui_runtime, window) = shown();
    let id = ui_runtime.presentation_id();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let mut wait = lease
        .call::<method::WaitFrames>(
            serde_json::from_value(serde_json::json!({
                "window": at,
                "frames": 1_000_000,
                "timeout_ms": 60_000,
            }))
            .expect("the parameters a client writes"),
        )
        .expect("room");
    let mut layers = lease
        .call::<method::InspectLayerTree>(flui_protocol::inspect::InspectParams::new(at))
        .expect("room");
    let mut act = lease
        .call::<method::ElementScrollIntoView>(
            serde_json::from_value(serde_json::json!({
                "target": {
                    "locator": {
                        "window": at,
                        "name": { "match": "exact", "text": "Nowhere" },
                    }
                },
                "timeout_ms": 60_000,
            }))
            .expect("the parameters a client writes"),
        )
        .expect("room");
    let _report = ui_runtime.drain_commands();
    assert!(wait.try_take().is_none(), "the wait is parked");
    assert!(layers.try_take().is_none(), "the layer read is parked");
    assert!(act.try_take().is_none(), "the act is held");

    lease.end();
    let _report = ui_runtime.drain_commands();
    for (kind, answered) in [
        ("wait", wait.try_take().map(|answer| answer.map(drop))),
        (
            "layer read",
            layers.try_take().map(|answer| answer.map(drop)),
        ),
        ("scroll act", act.try_take().map(|answer| answer.map(drop))),
    ] {
        let refused = answered
            .unwrap_or_else(|| panic!("the end answers the {kind}"))
            .expect_err("a request of an ended lease");
        assert_eq!(refused.code, ErrorCode::Gone, "{kind}: {refused:?}");
    }
    let state = ui_runtime.presentations.get(id).expect("open");
    assert!(
        state.agent_waits.borrow().is_empty(),
        "no wait stays parked"
    );
    assert!(
        state.agent_layer_reads.borrow().is_empty(),
        "no layer read stays parked"
    );
}

/// A runtime admits 32 observers' leases over all its windows: with seven in each of four
/// windows and four in a fifth, the next observer is refused `busy` in a window that has room,
/// and a driver is still admitted there.
///
/// Fails if the runtime's bound is not held, or if it refuses a driver.
#[test]
fn a_runtime_admits_thirty_two_observers_and_a_driver_past_them() {
    use crate::ui_runtime::agent_lease::{MAX_RUNTIME_OBSERVERS, MAX_WINDOW_OBSERVERS};

    let (mut ui_runtime, window) = shown();
    let mut windows = vec![window];
    for _ in 0..MAX_RUNTIME_OBSERVERS / MAX_WINDOW_OBSERVERS {
        let id = ui_runtime.install_second_presentation_for_test();
        windows.push(
            ui_runtime
                .dev_agent_window(id, &Trail::new())
                .expect("vended"),
        );
    }
    let observers: Vec<WindowLease> = (0..MAX_RUNTIME_OBSERVERS)
        .map(|n| {
            open(
                &ui_runtime,
                &windows[n / MAX_WINDOW_OBSERVERS],
                ClientRole::Observer,
            )
            .unwrap_or_else(|refused| panic!("observer {n}: {refused:?}"))
        })
        .collect();
    let last = windows.last().expect("windows");
    let refused = open(&ui_runtime, last, ClientRole::Observer)
        .expect_err("an observer past the runtime's bound");
    assert_eq!(refused.code, ErrorCode::Busy, "{refused:?}");
    assert_eq!(
        refused.retry,
        flui_protocol::error::Retry::Soon,
        "{refused:?}"
    );
    open(&ui_runtime, last, ClientRole::Driver).expect("a driver is not an observer");
    assert_eq!(observers.len(), MAX_RUNTIME_OBSERVERS);
}

/// Two leases in one window are given different recording numbers, so a stop names one
/// recording of the window by its number.
///
/// Fails if each lease numbers its holds on its own.
#[test]
fn two_leases_in_one_window_are_given_different_numbers() {
    let (ui_runtime, window) = shown();
    let at = window.id();
    let first = open(&ui_runtime, &window, ClientRole::Driver).expect("the seat is free");
    let second = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let start = |lease: &WindowLease| -> Recording {
        served(
            &ui_runtime,
            lease
                .call::<method::RecordingStart>(RecordParams::input(Some(at)))
                .expect("room"),
        )
        .expect("the recording starts")
    };
    let (one, two) = (start(&first), start(&second));
    assert_ne!(one.recording, two.recording, "{one:?} {two:?}");
}

/// A recording whose start's answer was dropped unread still writes its rows into the lease's
/// stream: the start is served, and the lease holds the recording until it ends.
///
/// Fails if a start whose asker went away holds a recording that writes nowhere.
#[test]
fn a_recording_whose_start_answer_was_dropped_writes_to_the_stream() {
    use flui_protocol::events::Event;

    let (ui_runtime, window) = shown();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let asked = lease
        .call::<method::RecordingStart>(RecordParams::input(Some(at)))
        .expect("room");
    drop(asked);
    let _report = ui_runtime.drain_commands();
    ui_runtime.record_preferences(
        1,
        std::sync::Arc::new(flui_platform::SystemPreferences::default()),
    );
    let _report = ui_runtime.drain_commands();
    let mut rows = Vec::new();
    while let Some(event) = lease.stream().try_next() {
        if let Event::RecordingRow(row) = event {
            rows.push(row.row);
        }
    }
    assert!(
        rows.iter()
            .any(|row| matches!(row, flui_protocol::input_recording::Row::Preferences(_))),
        "{rows:?}"
    );
}

/// A recording whose start was withdrawn after the window took it writes its rows into the
/// lease's stream and is among the lease's holds, so the client that was told the start may have
/// run finds it and can stop it.
///
/// Fails if withdrawing a call the window had taken undoes it, or leaves a hold nobody names.
#[test]
fn a_recording_whose_start_was_withdrawn_still_writes_to_its_stream_and_is_listed() {
    use flui_protocol::events::Event;
    use flui_view::dev_agent::Withdrawal;

    let (ui_runtime, window) = shown();
    let at = window.id();
    let lease = open(&ui_runtime, &window, ClientRole::Observer).expect("an observer");
    let asked = lease
        .call::<method::RecordingStart>(RecordParams::input(Some(at)))
        .expect("room");
    let _report = ui_runtime.drain_commands();
    assert!(
        matches!(asked.withdraw(), Withdrawal::Taken),
        "the window took the call as it drained"
    );
    ui_runtime.record_preferences(
        1,
        std::sync::Arc::new(flui_platform::SystemPreferences::default()),
    );
    let _report = ui_runtime.drain_commands();
    let recorded = std::iter::from_fn(|| lease.stream().try_next()).any(|event| {
        matches!(event, Event::RecordingRow(row)
            if matches!(row.row, flui_protocol::input_recording::Row::Preferences(_)))
    });
    assert!(recorded, "the rows are in the stream");
    let holds = served(&ui_runtime, lease.holds().expect("room")).expect("the holds");
    assert_eq!(holds.recordings.len(), 1, "{holds:?}");
}
