//! A scene's motion tracks on the raster side (ADR-0439 §3, §6), on the testing backend: the
//! executor draws a frame whose tracks move again at each tick of its cadence, with no frame
//! from the owner, until the last track settles.

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use flui_engine::{
    Error, RasterExecutor, RasterSender,
    executor::{
        FrameOutcome, FrameStatus, PresentOutcome, RasterCommand, SendOutcome, SlotChange,
        SlotConfig, SlotFailure, SlotId, SlotPhase, SlotTarget, SlotVisibility,
    },
    testing::{ScriptedAnswer, ScriptedSlots, SlotCall},
};
use flui_foundation::{
    FrameEpoch, FrameStamp, ManualClock, PresentationAddress, PresentationId, SurfaceGeneration,
    UiRuntimeId,
    geometry::{DeviceSize, Matrix4},
};
use flui_layer::{
    DamageRegion, FullReason, Layer, LayerTree, MotionTrack, Scene, SceneSnapshot, Spring,
    SpringTrack, TrackCadence, TrackSettled, TrackTime, TransformLayer, TransformTrack,
};

/// One refresh of a 120 Hz display.
const INTERVAL: Duration = Duration::from_nanos(8_333_333);

/// An inline executor over the testing backend on a manual clock.
struct Rig {
    executor: RasterExecutor<ScriptedSlots>,
    sender: RasterSender,
    backend: ScriptedSlots,
    wakes: Arc<AtomicUsize>,
    clock: ManualClock,
    slot: SlotId,
    address: PresentationAddress,
    generation: SurfaceGeneration,
    epoch: FrameEpoch,
}

fn rig() -> Rig {
    let clock = ManualClock::new();
    let backend = ScriptedSlots::new();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let (mut executor, sender) = RasterExecutor::new(
        backend.clone(),
        Rc::new(clock.clone()),
        move || {
            counted.fetch_add(1, Ordering::SeqCst);
        },
        || {},
    );
    let (slot, address, generation) = attach(&sender);
    let _ = executor.step();
    assert_eq!(
        sender.slot_status(slot).map(|record| record.phase),
        Some(SlotPhase::Attached)
    );
    Rig {
        executor,
        sender,
        backend,
        wakes,
        clock,
        slot,
        address,
        generation,
        epoch: FrameEpoch::ZERO,
    }
}

fn attach(sender: &RasterSender) -> (SlotId, PresentationAddress, SurfaceGeneration) {
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let receipt = sender
        .send(RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(8, 8),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("the attach is accepted");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("a positive size configures the slot: {receipt:?}");
    };
    (slot, address, generation)
}

/// A translation along x from 0 to 120 on a critically damped spring released at `start`,
/// resting within half a pixel: it settles about 0.76 s later.
fn track(start: TrackTime) -> TransformTrack {
    let spring = Spring::try_with_damping_ratio(1.0, 100.0, 1.0).expect("a spring");
    let axis = |to: f64| {
        MotionTrack::from(SpringTrack::try_new(spring, start, 0.0, to, 0.5).expect("an axis"))
    };
    TransformTrack::translation(axis(120.0), axis(0.0))
}

/// A scene of one layer that follows `track`.
fn tracked_scene(track: TransformTrack) -> Scene {
    Scene::new(LayerTree::new(Layer::from(TransformLayer::tracked(
        Matrix4::IDENTITY,
        track,
    ))))
}

/// A frame of `scene` for the slot `stamp` names, sampled on `cadence` when one is given.
fn frame(
    slot: SlotId,
    stamp: FrameStamp,
    scene: Scene,
    cadence: Option<TrackCadence>,
) -> RasterCommand {
    let snapshot = SceneSnapshot::new(stamp, DamageRegion::Unchanged, scene);
    RasterCommand::Frame {
        slot,
        snapshot: match cadence {
            Some(cadence) => snapshot.cadence(cadence),
            None => snapshot,
        },
    }
}

impl Rig {
    fn now(&self) -> TrackTime {
        TrackTime::now(&self.clock)
    }

    /// Send the slot's next frame of `scene` and turn the executor; answers the frame's verdict.
    fn send(&mut self, scene: Scene, cadence: Option<TrackCadence>) -> FrameStatus {
        self.epoch = self.epoch.next();
        let stamp = FrameStamp::new(self.address, self.epoch, self.generation);
        let _receipt = self
            .sender
            .send(frame(self.slot, stamp, scene, cadence))
            .expect("the frame is accepted");
        let _ = self.executor.step();
        let mut settled: Vec<FrameOutcome> = Vec::new();
        assert_eq!(self.sender.drain_outcomes(self.slot, &mut settled), 1);
        settled[0].status
    }

    /// A frame of a spring released now, on a cadence anchored now; answers the track and the
    /// cadence.
    fn send_spring(&mut self) -> (TransformTrack, TrackCadence) {
        let start = self.now();
        let track = track(start);
        let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
        assert_eq!(
            self.send(tracked_scene(track), Some(cadence)),
            FrameStatus::Presented
        );
        (track, cadence)
    }

    /// The time each render so far sampled the slot's tracks at.
    fn sampled(&self) -> Vec<TrackTime> {
        self.backend
            .sampled()
            .into_iter()
            .map(|(_, at)| at)
            .collect::<Vec<TrackTime>>()
    }
}

/// The owner sends one frame of a spring and nothing after it. Each turn of the executor draws
/// the scene at the cadence's newest tick, once per tick and in full, and reports the next
/// tick; the tick at or past the settle time is the last, and the slot's record says the screen
/// shows the scene at rest.
///
/// Red-check: without the `tick` call in `RasterExecutor::step` the renders stop at the frame's
/// own; without the settle branch the ticks never end.
#[test]
fn a_tracked_scene_is_drawn_at_each_tick_with_no_frame_from_the_owner() {
    let mut rig = rig();
    let start = rig.now();
    let (track, cadence) = rig.send_spring();
    let tick = |n: u32| start.saturating_add(INTERVAL * n);
    assert_eq!(rig.sampled(), [start], "the frame is drawn at its own tick");
    let wakes = rig.wakes.load(Ordering::SeqCst);

    // No time passed: the tick shown is the newest.
    let idle = rig.executor.step();
    assert_eq!((idle.ticks, idle.next_tick), (0, Some(tick(1))));
    assert_eq!(rig.backend.renders().len(), 1);

    // One refresh later the scene is drawn again, in full, with nothing sent.
    rig.clock.advance(INTERVAL + Duration::from_micros(100));
    let first = rig.executor.step();
    assert_eq!((first.ticks, first.settled), (1, 0));
    assert_eq!(first.next_tick, Some(tick(2)));
    assert_eq!(rig.sampled(), [start, tick(1)]);
    assert_eq!(
        rig.backend.renders()[1],
        (rig.slot, DamageRegion::Full(FullReason::TrackSampled))
    );

    // A turn that comes three refreshes late draws the newest tick once, not each one missed.
    rig.clock.advance(INTERVAL * 3);
    let late = rig.executor.step();
    assert_eq!((late.ticks, late.next_tick), (1, Some(tick(5))));
    assert_eq!(rig.sampled(), [start, tick(1), tick(4)]);
    assert_eq!(
        rig.wakes.load(Ordering::SeqCst),
        wakes,
        "a tick that settles nothing wakes nobody"
    );
    assert_eq!(rig.sender.take_track_settled(rig.slot), None);

    // Past the settle time the scene is drawn at rest once, and the ticks end.
    let settles = track.settles_at();
    rig.clock
        .advance(settles.saturating_duration_since(rig.now()) + INTERVAL);
    let last = rig.executor.step();
    assert_eq!((last.ticks, last.next_tick), (1, None));
    let shown = *rig.sampled().last().expect("a render");
    assert!(shown >= settles, "the last tick is at rest");
    assert_eq!(shown, cadence.tick_at_or_before(rig.now()));
    assert_eq!(
        rig.sender.take_track_settled(rig.slot),
        Some(TrackSettled {
            frame: FrameStamp::new(rig.address, rig.epoch, rig.generation),
            at: shown,
        })
    );
    assert_eq!(rig.sender.take_track_settled(rig.slot), None, "taken once");
    assert_eq!(
        rig.wakes.load(Ordering::SeqCst),
        wakes + 1,
        "the owner is woken for the report"
    );

    rig.clock.advance(INTERVAL * 4);
    let after = rig.executor.step();
    assert_eq!((after.ticks, after.next_tick), (0, None));
    assert_eq!(rig.backend.renders().len(), 4);
}

/// A frame is drawn at rest and asks for no tick unless it carries both a track and a cadence,
/// and a frame that replaces a moving scene is drawn in full whatever damage it carries.
///
/// Red-check: with `sampled` dropped from `render` the replacing frame is drawn with its own
/// `Unchanged` damage, over a target the ticks moved.
#[test]
fn a_frame_is_sampled_only_with_a_track_and_a_cadence() {
    let mut rig = rig();
    let start = rig.now();
    let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");

    assert_eq!(
        rig.send(Scene::default(), Some(cadence)),
        FrameStatus::Presented
    );
    assert_eq!(
        rig.send(tracked_scene(track(start)), None),
        FrameStatus::Presented
    );
    assert_eq!(rig.sampled(), [TrackTime::REST, TrackTime::REST]);
    rig.clock.advance(INTERVAL * 2);
    let idle = rig.executor.step();
    assert_eq!((idle.ticks, idle.next_tick), (0, None));

    // A moving scene, then a frame with no track at all: the ticks end with it.
    let _spring = rig.send_spring();
    rig.clock.advance(INTERVAL);
    assert_eq!(rig.executor.step().ticks, 1);
    assert_eq!(rig.send(Scene::default(), None), FrameStatus::Presented);
    let renders = rig.backend.renders();
    assert_eq!(
        renders.last(),
        Some(&(rig.slot, DamageRegion::Full(FullReason::TrackSampled))),
        "the frame repaints what the ticks moved"
    );
    rig.clock.advance(INTERVAL * 2);
    let ended = rig.executor.step();
    assert_eq!((ended.ticks, ended.next_tick), (0, None));
    assert_eq!(rig.backend.renders().len(), renders.len());
    assert_eq!(
        rig.sender.take_track_settled(rig.slot),
        None,
        "the owner took the track away: nothing settled"
    );
}

/// What ends a slot's ticks before its tracks settle.
#[derive(Debug, Clone, Copy)]
enum Ending {
    Hidden,
    Resized,
    NotShown,
    Refused,
    SurfaceLost,
    Panicked,
    GpuFault,
}

/// A tick that cannot draw ends the slot's ticks: a hidden or resized slot draws nothing more
/// until the owner's next frame, a tick the backend answers "not shown" ends them with nothing
/// held, and a render that fails or panics leaves its failure in the slot's record and wakes the
/// owner; a refusal that lost the surface mints the slot's next generation, and only a panic or
/// a GPU fault lets the painter go. The owner's next frame is drawn in full at its own tick.
///
/// Red-check: with the generation check out of `tick` the resized slot keeps drawing the scene
/// sized for the surface it no longer has; without the painter reset of a fault the GPU fault
/// row keeps the painter epoch.
#[test]
fn a_tick_that_cannot_draw_ends_the_ticks() {
    for ending in [
        Ending::Hidden,
        Ending::Resized,
        Ending::NotShown,
        Ending::Refused,
        Ending::SurfaceLost,
        Ending::Panicked,
        Ending::GpuFault,
    ] {
        let mut rig = rig();
        let _spring = rig.send_spring();
        rig.clock.advance(INTERVAL);
        assert_eq!(rig.executor.step().ticks, 1, "{ending:?}");
        let drawn = rig.backend.renders().len();
        let wakes = rig.wakes.load(Ordering::SeqCst);
        let painter = rig.sender.device().painter_epoch;
        match ending {
            Ending::Hidden => {
                let _receipt = rig
                    .sender
                    .send(RasterCommand::Configure {
                        slot: rig.slot,
                        change: SlotChange::Visibility(SlotVisibility::Hidden),
                    })
                    .expect("accepted");
            }
            Ending::Resized => {
                let receipt = rig
                    .sender
                    .send(RasterCommand::Configure {
                        slot: rig.slot,
                        change: SlotChange::Size(DeviceSize::new(16, 16)),
                    })
                    .expect("accepted");
                let SendOutcome::Configured(generation) = receipt else {
                    panic!("a resize mints a generation: {receipt:?}");
                };
                rig.generation = generation;
            }
            Ending::NotShown => rig
                .backend
                .script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown)),
            Ending::SurfaceLost => rig
                .backend
                .script_render(ScriptedAnswer::Fail(Error::SurfaceLost)),
            Ending::Refused => rig
                .backend
                .script_render(ScriptedAnswer::Fail(Error::GpuBackpressure)),
            Ending::Panicked => rig.backend.script_render(ScriptedAnswer::Panic),
            Ending::GpuFault => rig.backend.script_render(ScriptedAnswer::Fail(Error::Gpu {
                fault: flui_foundation::GpuFault::OutOfMemory,
                message: "the device refused the tick".to_owned(),
            })),
        }
        rig.clock.advance(INTERVAL);
        let ended = rig.executor.step();
        assert_eq!((ended.ticks, ended.next_tick), (0, None), "{ending:?}");
        assert!(
            !rig.backend
                .calls()
                .iter()
                .any(|call| matches!(call, SlotCall::NotPresented(..))),
            "{ending:?}: a tick tells the window nothing, since the owner's frame may be on its way"
        );
        let failure = rig.sender.take_failure(rig.slot);
        let woken = rig.wakes.load(Ordering::SeqCst) - wakes;
        match ending {
            Ending::NotShown => {
                assert!(failure.is_none(), "{failure:?}");
                assert_eq!(
                    rig.backend.renders().len(),
                    drawn + 1,
                    "the backend was asked"
                );
                assert_eq!(woken, 0, "nothing is held for the owner");
            }
            Ending::SurfaceLost => {
                assert!(
                    matches!(failure, Some(SlotFailure::Refused(Error::SurfaceLost))),
                    "{failure:?}"
                );
                assert_eq!(woken, 1, "the owner is woken for the failure");
                let required = rig
                    .sender
                    .slot_status(rig.slot)
                    .expect("the owner holds the slot")
                    .required_generation;
                assert_ne!(
                    required, rig.generation,
                    "a lost surface mints a generation"
                );
                rig.generation = required;
            }
            Ending::Hidden | Ending::Resized => {
                assert!(failure.is_none(), "{ending:?}: {failure:?}");
                assert_eq!(rig.backend.renders().len(), drawn, "{ending:?}");
            }
            Ending::Refused => {
                assert!(
                    matches!(failure, Some(SlotFailure::Refused(Error::GpuBackpressure))),
                    "{failure:?}"
                );
                assert_eq!(woken, 1, "the owner is woken for the failure");
            }
            Ending::Panicked => {
                let Some(SlotFailure::Panicked(payload)) = failure else {
                    panic!("the panic is held for the owner: {failure:?}");
                };
                flui_foundation::panic::discard_payload(payload);
                assert_eq!(woken, 1, "the owner is woken for the failure");
            }
            Ending::GpuFault => {
                assert!(
                    matches!(
                        failure,
                        Some(SlotFailure::Refused(Error::Gpu {
                            fault: flui_foundation::GpuFault::OutOfMemory,
                            ..
                        }))
                    ),
                    "{failure:?}"
                );
                assert_eq!(woken, 1, "the owner is woken for the failure");
            }
        }
        assert_eq!(rig.sender.take_track_settled(rig.slot), None, "{ending:?}");
        assert_eq!(
            rig.sender.device().painter_epoch != painter,
            matches!(ending, Ending::Panicked | Ending::GpuFault),
            "{ending:?}: a tick that panicked or that the device refused, and no other, let the \
             painter go"
        );
        rig.clock.advance(INTERVAL * 3);
        assert_eq!(rig.executor.step().ticks, 0, "{ending:?}: the ticks ended");

        if matches!(ending, Ending::Hidden) {
            continue;
        }
        // The owner's next frame takes the tracks up again, in full.
        let before = rig.backend.renders().len();
        let _spring = rig.send_spring();
        let renders = rig.backend.renders();
        assert_eq!(renders.len(), before + 1, "{ending:?}");
        assert!(
            matches!(renders[before].1, DamageRegion::Full(_)),
            "{ending:?}: {:?}",
            renders[before].1
        );
        rig.clock.advance(INTERVAL);
        assert_eq!(
            rig.executor.step().ticks,
            1,
            "{ending:?}: the ticks run again"
        );
    }
}

/// A tick the device refused counts in its slot's run of faults like a frame: after two refused
/// lent scenes and a frame that presented nothing, a refused tick is the third and loses the
/// device, and a panic of that loss is the slot's held failure, in place of the tick's refusal.
///
/// Red-check: drop the panic of the call after a tick's draw and the slot holds the refusal.
#[test]
fn a_panic_losing_the_device_after_a_refused_tick_is_held() {
    let refused = || {
        ScriptedAnswer::Fail(Error::Gpu {
            fault: flui_foundation::GpuFault::OutOfMemory,
            message: "the device refused the draw".to_owned(),
        })
    };
    let mut rig = rig();
    for _ in 0..2 {
        rig.backend.script_render(refused());
        let lent = rig.executor.render_immediate(
            rig.slot,
            &tracked_scene(track(rig.now())),
            flui_engine::executor::FontReset::Keep,
        );
        assert!(matches!(lent, Err(Error::Gpu { .. })), "{lent:?}");
    }
    let start = rig.now();
    rig.backend
        .script_render(ScriptedAnswer::Answer(PresentOutcome::NoDamage));
    let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
    assert_eq!(
        rig.send(tracked_scene(track(start)), Some(cadence)),
        FrameStatus::NoPresent
    );
    rig.backend.script_render(refused());
    rig.backend.panic_in_next_lose_device();
    rig.clock.advance(INTERVAL);
    let _ = rig.executor.step();
    let failure = rig.sender.take_failure(rig.slot);
    let Some(SlotFailure::Panicked(payload)) = failure else {
        panic!("the loss's panic is held: {failure:?}");
    };
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("scripted lose_device panic")
    );
    flui_foundation::panic::discard_payload(payload);
}

/// The owner sends one frame of a spring to a raster thread and then does nothing for 80 ms, as
/// a UI thread blocked in a long build does. The thread draws the scene at every 120 Hz tick of
/// that time on its own: nine or ten frames one refresh apart, each at a different place.
///
/// The clock is the system's, so a host that suspends the raster thread for longer than a
/// refresh leaves a gap in one attempt; the test asks for one attempt in five without one.
///
/// Red-check: without `tick_due_in` in the thread's wait the thread sleeps until the next ring
/// and the frame's own render is the only one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_raster_thread_draws_a_spring_while_the_owner_is_blocked() {
    use flui_foundation::SystemClock;

    const BLOCKED: Duration = Duration::from_millis(80);
    const ATTEMPTS: usize = 5;

    let mut gaps = Vec::new();
    for _ in 0..ATTEMPTS {
        let backend = ScriptedSlots::new();
        let (handle, sender) =
            RasterExecutor::spawn(backend.clone(), Arc::new(SystemClock), || {}, None)
                .expect("the raster thread starts");
        let (slot, address, generation) = attach(&sender);
        let start = TrackTime::now(&SystemClock);
        let track = track(start);
        let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
        let stamp = FrameStamp::new(address, FrameEpoch::ZERO.next(), generation);
        let _receipt = sender
            .send(frame(slot, stamp, tracked_scene(track), Some(cadence)))
            .expect("the frame is accepted");

        // The owner is blocked: it sends nothing and drains nothing.
        std::thread::sleep(BLOCKED);
        let end = TrackTime::now(&SystemClock);
        let sampled = backend
            .sampled()
            .into_iter()
            .map(|(_, at)| at)
            .filter(|at| *at <= cadence.tick_at_or_before(start.saturating_add(BLOCKED)))
            .collect::<Vec<TrackTime>>();
        drop(sender);
        drop(handle);

        // Every draw is on the cadence, later than the one before, and somewhere new.
        let places = sampled
            .iter()
            .map(|at| track.offset_at(*at).dx)
            .collect::<Vec<f64>>();
        for (pair, moved) in sampled.windows(2).zip(places.windows(2)) {
            assert!(pair[0] < pair[1], "{sampled:?}");
            assert_eq!(cadence.tick_at_or_before(pair[1]), pair[1], "{sampled:?}");
            assert!(moved[0] < moved[1], "{places:?}");
        }
        assert!(
            end < track.settles_at(),
            "the spring outlasts the blocked owner"
        );
        let steady = sampled
            .windows(2)
            .all(|pair| pair[1].saturating_duration_since(pair[0]) == INTERVAL);
        if steady && (9..=10).contains(&sampled.len()) {
            return;
        }
        gaps.push(sampled.len());
    }
    panic!("no attempt of {ATTEMPTS} drew 9 or 10 frames one refresh apart: {gaps:?}");
}

/// A raster thread asks before each tick whether it has room, and draws none without.
/// It asks again for the one refused a quarter of a refresh later, and draws it then
/// where the window's frame had nothing to draw; the next one is due as ever. The one
/// the spring settles at is drawn without asking, since the owner is told of it. An
/// executor on the owner's thread, which draws a tick in a frame of the window's, asks
/// nothing.
///
/// Red-check: draw a tick whatever the answer, and the refused one is drawn; take a
/// refused tick for passed, and its refresh shows nothing new; keep it as due, and the
/// thread asks for it again at each turn.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_tick_without_room_is_asked_for_again_within_its_refresh() {
    use std::sync::atomic::AtomicBool;

    let eventually = |what: &str, ready: &dyn Fn() -> bool| {
        let started = std::time::Instant::now();
        while !ready() {
            assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let clock = ManualClock::new();
    let backend = ScriptedSlots::new();
    let room = Arc::new(AtomicBool::new(false));
    let refused = Arc::new(AtomicUsize::new(0));
    backend.answer_tick_room_with({
        let (room, refused) = (Arc::clone(&room), Arc::clone(&refused));
        move || {
            let has = room.load(Ordering::SeqCst);
            refused.fetch_add(usize::from(!has), Ordering::SeqCst);
            has
        }
    });
    let (handle, sender) =
        RasterExecutor::spawn(backend.clone(), Arc::new(clock.clone()), || {}, None)
            .expect("the raster thread starts");
    let (slot, address, generation) = attach(&sender);
    let start = TrackTime::now(&clock);
    let track = track(start);
    let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
    let stamp = FrameStamp::new(address, FrameEpoch::ZERO.next(), generation);
    let _receipt = sender
        .send(frame(slot, stamp, tracked_scene(track), Some(cadence)))
        .expect("the frame is accepted");
    eventually("drew the frame", &|| backend.renders().len() == 1);

    clock.advance(INTERVAL);
    eventually("asked for room", &|| refused.load(Ordering::SeqCst) == 1);
    // Several turns of the thread, which reads a clock that stands still again.
    std::thread::sleep(INTERVAL * 5);
    assert_eq!(backend.tick_asks(), [INTERVAL], "once at one time");
    assert_eq!(backend.renders().len(), 1, "the tick had no room");

    clock.advance(INTERVAL / 4);
    eventually("asked again", &|| refused.load(Ordering::SeqCst) == 2);
    room.store(true, Ordering::SeqCst);
    let quarter = INTERVAL / 4;
    for (later, tick, asks) in [
        (quarter, 1, 3),
        (INTERVAL.saturating_sub(quarter * 2), 2, 4),
    ] {
        let drawn = backend.renders().len();
        clock.advance(later);
        eventually("drew the tick", &|| backend.renders().len() == drawn + 1);
        let (_, at) = *backend.sampled().last().expect("a render");
        assert_eq!(at, start.saturating_add(INTERVAL * tick));
        assert_eq!(backend.tick_asks().len(), asks);
    }

    room.store(false, Ordering::SeqCst);
    let settles = (track.settles_at()).saturating_duration_since(TrackTime::now(&clock));
    clock.advance(settles + INTERVAL);
    eventually("drew the scene at rest", &|| backend.renders().len() == 4);
    assert_eq!(backend.tick_asks().len(), 4, "the last tick asks nobody");
    eventually("told the owner", &|| {
        sender.take_track_settled(slot).is_some()
    });
    drop(sender);
    drop(handle);

    let mut inline = rig();
    inline.backend.answer_tick_room_with(|| false);
    let _spring = inline.send_spring();
    inline.clock.advance(INTERVAL);
    assert_eq!(inline.executor.step().ticks, 1);
    assert_eq!(inline.backend.tick_asks(), [Duration::ZERO; 0]);
}

/// A tick that had room and presents nothing says so, since nothing else gives the
/// window its room back; one that presents says it by the present. A window whose
/// answer panics gets no tick, its owner the panic, and the slot's next frame, which
/// moves nothing, is drawn in full over what the ticks left. A panic of the notice is
/// the owner's too, which is woken for it.
///
/// Red-check: tell the window of no tick's end, and the hidden one keeps its room;
/// end the ticks at the panic alone, and the next frame draws no damage; keep the
/// panic of the notice without a word, and the owner sleeps over it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_tick_with_room_ends_by_its_present_or_a_notice() {
    let eventually = |what: &str, ready: &dyn Fn() -> bool| {
        let started = std::time::Instant::now();
        while !ready() {
            assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let clock = ManualClock::new();
    let backend = ScriptedSlots::new();
    // How many renders the owner was last woken after.
    let woken_after = Arc::new(AtomicUsize::new(0));
    let wake = {
        let (woken_after, backend) = (Arc::clone(&woken_after), backend.clone());
        move || woken_after.store(backend.renders().len(), Ordering::SeqCst)
    };
    let (handle, sender) =
        RasterExecutor::spawn(backend.clone(), Arc::new(clock.clone()), wake, None)
            .expect("the raster thread starts");
    let (slot, address, generation) = attach(&sender);
    let mut epoch = FrameEpoch::ZERO;
    let mut send = |(scene, cadence): (Scene, Option<TrackCadence>)| {
        epoch = epoch.next();
        let stamp = FrameStamp::new(address, epoch, generation);
        // The thread holds a frame back while two settlements wait undrained.
        let _drained = sender.drain_outcomes(slot, &mut Vec::new());
        let _receipt = sender
            .send(frame(slot, stamp, scene, cadence))
            .expect("the frame is accepted");
    };
    let spring = || {
        let start = TrackTime::now(&clock);
        let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
        (tracked_scene(track(start)), Some(cadence))
    };
    let take_panic = || {
        let failure = std::cell::RefCell::new(None);
        eventually("held the panic", &|| {
            let held = sender.take_failure(slot);
            let holds = held.is_some();
            *failure.borrow_mut() = held;
            holds
        });
        let Some(SlotFailure::Panicked(payload)) = failure.into_inner() else {
            panic!("the panic is held for the owner");
        };
        flui_foundation::panic::discard_payload(payload);
    };
    let ended = || {
        let told = |call: &SlotCall| matches!(call, SlotCall::TickNotPresented(_));
        backend.calls().iter().filter(|call| told(call)).count()
    };
    send(spring());
    eventually("drew the frame", &|| backend.renders().len() == 1);
    clock.advance(INTERVAL);
    eventually("drew a tick", &|| backend.renders().len() == 2);
    backend.script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    clock.advance(INTERVAL);
    eventually("told the end of a hidden tick", &|| ended() == 1);
    assert_eq!(backend.renders().len(), 3);

    send(spring());
    eventually("drew the next frame", &|| backend.renders().len() == 4);
    backend.answer_tick_room_with(|| panic!("the window's answer"));
    clock.advance(INTERVAL);
    take_panic();
    assert_eq!((backend.renders().len(), ended()), (4, 1), "no tick");

    let at_rest = Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY));
    send((Scene::new(LayerTree::new(at_rest)), None));
    eventually("drew the frame at rest", &|| backend.renders().len() == 5);
    let (_, damage) = backend.renders()[4];
    assert!(matches!(damage, DamageRegion::Full(_)), "{damage:?}");

    backend.answer_tick_room_with(|| true);
    send(spring());
    eventually("drew the last frame", &|| backend.renders().len() == 6);
    backend.panic_in_next_tick_end();
    backend.script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    clock.advance(INTERVAL);
    eventually("woke the owner for the panic of the notice", &|| {
        woken_after.load(Ordering::SeqCst) == 7
    });
    take_panic();
    drop(sender);
    drop(handle);
}

/// A tick the executor draws with no frame from the owner holds the idle
/// release off as a frame does: the release is owed from the last tick drawn,
/// not from the owner's last frame.
///
/// Red-check: with `ticked.drawn` left out of the turn's draws the deadline
/// stays at the frame's time while the ticks keep drawing.
#[test]
fn a_tick_drawn_holds_the_idle_release_off() {
    use flui_foundation::MonotonicClock;

    let mut rig = rig();
    let framed = rig.clock.now();
    let _ = rig.send_spring();
    let idle = rig.executor.step();
    let deadline = idle
        .idle_release_at
        .expect("a frame drawn owes the release");
    let after = deadline.saturating_duration_since(framed);

    rig.clock.advance(INTERVAL * 2);
    let ticked = rig.executor.step();
    assert_eq!(ticked.ticks, 1);
    assert_eq!(ticked.idle_release_at, Some(rig.clock.now() + after));
}
