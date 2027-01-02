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

use crate::raster_thread::{eventually, stay_quiet_for};
use flui_engine::{
    Error, RasterExecutor, RasterSender,
    executor::{
        FrameStatus, PresentOutcome, RasterCommand, RasterOutcome, SendOutcome, SlotChange,
        SlotConfig, SlotFailure, SlotId, SlotPhase, SlotTarget, SlotVisibility, Ticks,
    },
    testing::{ScriptedAnswer, ScriptedSlots, SlotCall},
};
use flui_foundation::{
    FrameEpoch, FrameStamp, ManualClock, PresentationAddress, PresentationId, SurfaceGeneration,
    UiRuntimeId,
    geometry::{DevicePixelRatio, DeviceSize, Matrix4, Offset},
};
use flui_layer::{
    DamageRegion, Layer, LayerTree, MotionTrack, PathTrack, RepeatTrack, Scene, SceneSnapshot,
    ScrollRange, ScrollTrack, Spring, SpringTrack, TrackCadence, TrackSample, TrackSettled,
    TrackTime, TransformLayer, TransformTrack,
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
fn tracked_scene(track: &TransformTrack) -> Scene {
    Scene::new(LayerTree::new(Layer::from(TransformLayer::tracked(
        Matrix4::IDENTITY,
        track.clone(),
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

    /// Send the slot's next frame of `scene` and turn the executor, which draws every tick due;
    /// answers the frame's verdict.
    fn send(&mut self, scene: Scene, cadence: Option<TrackCadence>) -> FrameStatus {
        self.send_in(Ticks::Due, scene, cadence)
    }

    /// [`send`](Self::send) with a turn that draws `ticks`.
    fn send_in(
        &mut self,
        ticks: Ticks,
        scene: Scene,
        cadence: Option<TrackCadence>,
    ) -> FrameStatus {
        self.epoch = self.epoch.next();
        let stamp = FrameStamp::new(self.address, self.epoch, self.generation);
        let _receipt = self
            .sender
            .send(frame(self.slot, stamp, scene, cadence))
            .expect("the frame is accepted");
        let _ = self.executor.step_with(ticks);
        let mut settled: Vec<RasterOutcome> = Vec::new();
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
            self.send(tracked_scene(&track), Some(cadence)),
            FrameStatus::Presented
        );
        (track, cadence)
    }

    /// The ticks the slot's record counts: those shown, and those passed over.
    fn counted(&self) -> (u64, u64) {
        let status = (self.sender.slot_status(self.slot)).expect("the slot is attached");
        (status.ticks.shown, status.ticks.passed_over)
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
/// the scene at the cadence's newest tick, once per tick, and reports the next
/// tick; the tick at or past the settle time is the last, and the slot's record says the screen
/// shows the scene at rest.
///
/// Red-check: without the `tick` call in `RasterExecutor::step_with` the renders stop at the frame's own.
/// ```diff
/// src/executor.rs
/// -            let ticked = self.tick(index, ticks, &mut first);
/// +            let ticked = tracks::Ticked::default();
/// ```
/// Red-check: without the settle branch the ticks never end.
/// ```diff
/// src/executor/tracks.rs
/// -                let rests = at >= tracked.settles;
/// +                let rests = false;
/// ```
/// Red-check: without the count in `settle_tick` the slot's record says that none was shown.
/// ```diff
/// src/executor/tracks.rs
/// -                    state.count_ticks(1, passed_over);
/// +                    state.count_ticks(0, passed_over);
/// ```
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
    assert_eq!(
        (idle.ticks, rig.executor.next_track_tick()),
        (0, Some(tick(1)))
    );
    assert_eq!(rig.backend.renders().len(), 1);

    // One refresh later the scene is drawn again with nothing sent.
    rig.clock.advance(INTERVAL + Duration::from_micros(100));
    let first = rig.executor.step();
    assert_eq!((first.ticks, first.settled), (1, 0));
    assert_eq!(rig.executor.next_track_tick(), Some(tick(2)));
    assert_eq!(rig.sampled(), [start, tick(1)]);
    assert_eq!(
        rig.backend.renders()[1],
        (rig.slot, DamageRegion::Unchanged),
        "what the track moved is the backend's to add"
    );

    // A turn that comes three refreshes late draws the newest tick once, not each one missed.
    rig.clock.advance(INTERVAL * 3);
    let late = rig.executor.step();
    assert_eq!(
        (late.ticks, rig.executor.next_track_tick()),
        (1, Some(tick(5)))
    );
    assert_eq!(rig.sampled(), [start, tick(1), tick(4)]);
    assert_eq!(
        rig.counted(),
        (2, 2),
        "two came between, and none was the frame"
    );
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
    assert_eq!((last.ticks, rig.executor.next_track_tick()), (1, None));
    let shown = *rig.sampled().last().expect("a render");
    assert!(shown >= settles, "the last tick is at rest");
    assert_eq!(shown, cadence.tick_drawn_at(rig.now()));
    assert_eq!(
        rig.sender.take_track_settled(rig.slot),
        Some(TrackSettled::new(
            FrameStamp::new(rig.address, rig.epoch, rig.generation),
            shown
        ))
    );
    assert_eq!(rig.sender.take_track_settled(rig.slot), None, "taken once");
    assert_eq!(
        rig.wakes.load(Ordering::SeqCst),
        wakes + 1,
        "the owner is woken for the report"
    );

    rig.clock.advance(INTERVAL * 4);
    let after = rig.executor.step();
    assert_eq!((after.ticks, rig.executor.next_track_tick()), (0, None));
    assert_eq!(rig.backend.renders().len(), 4);
}

/// A frame shows its tracks at its own time, as it shows its animations, whenever it is drawn
/// before the refresh it is seen at. The ticks go on from that refresh, each one interval later
/// than the last, and a frame that comes after its refresh shows what a tick would by then.
///
/// Red-check: read the clock alone in `Sampling::of`, and a frame drawn an interval after its time
/// shows the next one's.
/// ```diff
/// src/executor/tracks.rs
/// -            Ticks::Due => track_now(clock, first).map(|now| cadence.tick_drawn_at(now)),
/// +            Ticks::Due => track_now(clock, first),
/// ```
/// Red-check: draw a tick at its own time, and it comes before the frame is seen.
/// ```diff
/// src/executor/tracks.rs
/// -        self.cadence.drawn_from(self.cadence.tick_after(tick))
/// +        self.cadence.tick_after(tick)
/// ```
/// Red-check: sample the last frame without what the slot showed, and its tracks step back.
/// ```diff
/// src/executor/turn.rs
/// -        let sampling = Sampling::of(&frame, turn.slot.shows_tick(), ticks, &**clock, turn.first);
/// +        let sampling = Sampling::of(&frame, None, ticks, &**clock, turn.first);
/// ```
#[test]
fn a_frame_shows_its_tracks_at_its_own_time_until_it_is_seen() {
    let mut rig = rig();
    let start = rig.now();
    let track = track(start);
    let tick = |n: u32| start.saturating_add(INTERVAL * n);
    // Seen two refreshes after its time.
    let of = |n: u32| {
        let cadence = TrackCadence::try_new(tick(n), INTERVAL).expect("a cadence");
        Some(cadence.seen_at(tick(n + 2)))
    };
    let slack = Duration::from_micros(100);

    // Each frame but the last is drawn on its own side of the refresh between.
    for (n, drawn_after) in [(0, INTERVAL + slack), (1, INTERVAL / 2), (2, slack)] {
        let now = tick(n).saturating_add(drawn_after);
        rig.clock.advance(now.saturating_duration_since(rig.now()));
        let sent = rig.send(tracked_scene(&track), of(n));
        assert_eq!(sent, FrameStatus::Presented);
    }
    assert_eq!(rig.sampled(), [tick(0), tick(1), tick(2)]);

    rig.clock.advance(INTERVAL);
    let early = rig.executor.step();
    assert_eq!(
        (early.ticks, rig.executor.next_track_tick()),
        (0, Some(tick(4)))
    );
    rig.clock.advance(INTERVAL);
    let seen = rig.executor.step();
    assert_eq!(
        (seen.ticks, rig.executor.next_track_tick()),
        (1, Some(tick(5)))
    );

    // A refresh late, and what the ticks showed meanwhile is not taken back.
    rig.clock.advance(INTERVAL);
    let late = rig.send(tracked_scene(&track), of(2));
    assert_eq!(late, FrameStatus::Presented);
    let farther = TrackCadence::try_new(tick(3), INTERVAL).expect("a cadence");
    let old = rig.send(tracked_scene(&track), Some(farther.seen_at(tick(6))));
    assert_eq!(old, FrameStatus::Presented);
    assert_eq!(rig.sampled()[3..], [tick(3), tick(4), tick(4)]);
}

/// An owner that turns the executor itself draws a moving scene in a frame of the window's that
/// has none of its own, at that frame's time, and never beside a frame that has one.
///
/// Red-check: draw the ticks due in a turn that is no frame, and the turn before a frame draws the
/// scene the frame draws again.
/// ```diff
/// src/executor/tracks.rs
/// -            Ticks::Due => track_now(&**clock, first).and_then(|now| Some((now, tracked.due(now)?))),
/// +            Ticks::Due | Ticks::None => {
/// +                track_now(&**clock, first).and_then(|now| Some((now, tracked.due(now)?)))
/// +            }
/// @@
/// -            Ticks::InFrame { .. } | Ticks::None => None,
/// +            Ticks::InFrame { .. } => None,
/// ```
/// Red-check: sample a frame by the clock, and one that is late shows another time than its
/// animations.
/// ```diff
/// src/executor/tracks.rs
/// -            Ticks::None | Ticks::InFrame { .. } => Some(cadence.anchor()),
/// +            Ticks::None | Ticks::InFrame { .. } => track_now(clock, first),
/// ```
#[test]
fn an_owner_draws_the_tracks_in_its_windows_frames() {
    let mut rig = rig();
    let start = rig.now();
    let (track, _) = rig.send_spring();
    assert!(rig.executor.tracks_move(rig.slot));
    // The display's refreshes are not on the grid of the first frame.
    let frame_at = |n: u32| start.saturating_add(INTERVAL * n + Duration::from_micros(300) * n);
    let slot = rig.slot;

    rig.clock.advance(INTERVAL * 8);
    assert_eq!(rig.executor.step_with(Ticks::None).ticks, 0);
    assert_eq!(
        rig.sampled(),
        [start],
        "a turn that is no frame draws nothing"
    );
    let draw = |rig: &mut Rig, slot, at| {
        let turned = rig.executor.step_with(Ticks::InFrame { slot, at });
        turned.ticks
    };
    let other = rig.sender.mint_slot().expect("a slot id is left");
    assert_eq!(draw(&mut rig, other, frame_at(1)), 0, "another window's");
    assert_eq!(draw(&mut rig, slot, frame_at(1)), 1);
    assert_eq!(draw(&mut rig, slot, frame_at(1)), 0, "drawn already");
    assert_eq!(draw(&mut rig, slot, start), 0, "a frame before it");
    assert_eq!(draw(&mut rig, slot, frame_at(2)), 1);
    assert_eq!(rig.sampled(), [start, frame_at(1), frame_at(2)]);
    assert_eq!(rig.counted(), (2, 0), "each at its window's refresh");

    // A frame with a scene shows the tracks itself, at its own time however late it is.
    let cadence = TrackCadence::try_new(frame_at(3), INTERVAL).expect("a cadence");
    let sent = rig.send_in(Ticks::None, tracked_scene(&track), Some(cadence));
    assert_eq!(sent, FrameStatus::Presented);
    assert_eq!(draw(&mut rig, slot, frame_at(3)), 0);
    assert_eq!(rig.sampled()[3..], [frame_at(3)]);
    assert_eq!(rig.counted(), (2, 0), "a frame is no tick");

    // The owner was late with this one: the scene stood still for four of its refreshes.
    let cadence = TrackCadence::try_new(frame_at(8), INTERVAL).expect("a cadence");
    let sent = rig.send_in(Ticks::None, tracked_scene(&track), Some(cadence));
    assert_eq!(sent, FrameStatus::Presented);
    assert_eq!(rig.counted(), (2, 4), "missed before a frame with a scene");
    // Another rate from here on, and back: each frame comes as late as the slower one has it.
    for (n, interval) in [(10, INTERVAL * 2), (12, INTERVAL)] {
        let cadence = TrackCadence::try_new(frame_at(n), interval).expect("a cadence");
        let sent = rig.send_in(Ticks::None, tracked_scene(&track), Some(cadence));
        assert_eq!(sent, FrameStatus::Presented);
        assert_eq!(rig.counted(), (2, 4), "{interval:?}");
    }
    let rest = Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY));
    let sent = rig.send_in(Ticks::None, Scene::new(LayerTree::new(rest)), None);
    assert_eq!(sent, FrameStatus::Presented);
    assert_eq!(rig.counted(), (2, 4), "a scene with no track has no time");
    let sent = rig.send_in(Ticks::None, tracked_scene(&track), Some(cadence));
    assert_eq!(sent, FrameStatus::Presented);

    let settles = track.settles_at();
    assert_eq!(draw(&mut rig, slot, settles), 1);
    assert!(!rig.executor.tracks_move(slot), "the scene is at rest");
    let settled = rig.sender.take_track_settled(slot).expect("a report");
    assert_eq!(settled.at, settles);
}

/// A tick whose tracks move nothing the window shows is drawn and not presented, so an owner
/// that turns the executor itself knows no display paces its next frame. The ticks and the frames
/// it stood through are not late ones once the layer comes into view.
///
/// Red-check: count such a tick among `ticks_presented`.
/// ```diff
/// src/executor.rs
/// -            outcome.ticks_presented += usize::from(ticked.presented);
/// +            outcome.ticks_presented += usize::from(ticked.drawn);
/// ```
/// Red-check: leave `tracks_seen` where the last present had it at a frame that presented nothing,
/// and the count of those passed over is not zero.
/// ```diff
/// src/executor/turn.rs
/// -                let _unseen = self.slot.shows_tracks(cadence, sampling.at, settles);
/// ```
#[test]
fn a_tick_that_changes_nothing_on_the_screen_is_no_present_and_no_late_one() {
    let mut rig = rig();
    let start = rig.now();
    let (track, _) = rig.send_spring();
    let slot = rig.slot;
    let frame_at = |n: u32| start.saturating_add(INTERVAL * n);
    let draw = |rig: &mut Rig, n| {
        let at = frame_at(n);
        let turned = rig.executor.step_with(Ticks::InFrame { slot, at });
        (turned.ticks, turned.ticks_presented)
    };
    let unchanged = || ScriptedAnswer::Answer(PresentOutcome::NoDamage);

    for n in 1..=4 {
        rig.backend.script_render(unchanged());
        assert_eq!(draw(&mut rig, n), (1, 0));
    }
    rig.backend.script_render(unchanged());
    let cadence = TrackCadence::try_new(frame_at(5), INTERVAL).expect("a cadence");
    let sent = rig.send_in(Ticks::None, tracked_scene(&track), Some(cadence));
    assert_eq!(sent, FrameStatus::NoPresent);
    assert_eq!(draw(&mut rig, 6), (1, 1));
    assert_eq!(rig.counted(), (1, 0), "every refresh had its tick");
    assert_eq!(draw(&mut rig, 9), (1, 1));
    assert_eq!(rig.counted(), (2, 2), "two were missed in view");

    // The layer leaves its scene out of sight, and another moves much later.
    let rest = Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY));
    rig.backend.script_render(unchanged());
    let sent = rig.send_in(Ticks::None, Scene::new(LayerTree::new(rest)), None);
    assert_eq!(sent, FrameStatus::NoPresent);
    let cadence = TrackCadence::try_new(frame_at(20), INTERVAL).expect("a cadence");
    let sent = rig.send_in(Ticks::None, tracked_scene(&track), Some(cadence));
    assert_eq!(sent, FrameStatus::Presented);
    assert_eq!(rig.counted(), (2, 2), "nothing moved in between");
}

/// A frame is drawn at rest and asks for no tick unless it carries both a track and a cadence,
/// and a frame that replaces a moving scene is drawn with the damage its owner sent: a layer that
/// left is in it wherever its track had it.
///
/// Red-check: sample every frame by the clock in `Sampling::of`, and one with no track or no
/// cadence is drawn at a time of its own.
/// ```diff
/// src/executor/tracks.rs
/// -        else {
/// -            return Self::AT_REST;
/// +        else {
/// +            let at = track_now(clock, first).unwrap_or(TrackTime::REST);
/// +            return Self { at, ..Self::AT_REST };
/// ```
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
        rig.send(tracked_scene(&track(start)), None),
        FrameStatus::Presented
    );
    assert_eq!(rig.sampled(), [TrackTime::REST, TrackTime::REST]);
    rig.clock.advance(INTERVAL * 2);
    let idle = rig.executor.step();
    assert_eq!((idle.ticks, rig.executor.next_track_tick()), (0, None));

    // A moving scene, then a frame with no track at all: the ticks end with it.
    let _spring = rig.send_spring();
    rig.clock.advance(INTERVAL);
    assert_eq!(rig.executor.step().ticks, 1);
    assert_eq!(rig.send(Scene::default(), None), FrameStatus::Presented);
    let renders = rig.backend.renders();
    assert_eq!(
        renders.last(),
        Some(&(rig.slot, DamageRegion::Unchanged)),
        "the frame owes what its owner says, and no more"
    );
    rig.clock.advance(INTERVAL * 2);
    let ended = rig.executor.step();
    assert_eq!((ended.ticks, rig.executor.next_track_tick()), (0, None));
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

/// A tick that cannot draw ends the slot's ticks: the slot was hidden or resized, or the tick
/// was not shown, was refused or panicked. Each wakes the owner with the word that the tracks
/// were cut on their way, and with its failure if it has one; the word stands until it is taken
/// or a frame is shown. A refusal that lost the surface mints the slot's next generation, and
/// only a panic or a GPU fault lets the painter go. The owner's next frame is drawn in full at
/// its own tick.
///
/// Red-check: with the generation check out of `tick` the resized slot keeps drawing the scene sized
/// for the surface it no longer has.
/// ```diff
/// src/executor/tracks.rs
/// -        if !slot.visibility.is_shown() || tracked.frame.stamp.surface_generation != slot.applied {
/// +        if !slot.visibility.is_shown() {
/// ```
/// Red-check: without the painter reset of a fault the GPU fault row keeps the painter epoch.
/// ```diff
/// src/executor/draw.rs
/// -                    shared.note_painter_reset();
/// -                    escalate(slot, rebuilds, fault)
/// +                    escalate(slot, rebuilds, fault)
/// ```
/// Red-check: end the ticks without a word, and an owner at rest never moves the tracks on.
/// ```diff
/// src/executor/tracks.rs
/// -        slot.inbox.lock().tracks_cut = true;
/// ```
/// Red-check: count only where the scene the ticks draw is still held, and those that nobody saw
/// meanwhile are not told.
/// ```diff
/// src/executor/turn.rs
/// -            passed_over: turn.passed_over(&frame, ending.status, &sampling),
/// +            passed_over: turn.passed_over(&frame, ending.status, &sampling)
/// +                * u64::from(previous.is_some()),
/// ```
/// Red-check: count from what a hidden window showed, and those that nobody looked at are told.
/// ```diff
/// src/executor/turn.rs
/// -            if !visibility.is_shown() {
/// -                self.slot.tracks_seen = None;
/// +            if !visibility.is_shown() {
/// ```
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
        assert_eq!(
            (ended.ticks, rig.executor.next_track_tick()),
            (0, None),
            "{ending:?}"
        );
        assert_eq!(rig.counted(), (1, 0), "{ending:?}: nobody saw this one");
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
                assert_eq!(woken, 1, "the owner is woken to draw the tracks on");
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
                assert_eq!(woken, 1, "{ending:?}: the owner is woken");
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
                drop(payload);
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
        assert!(rig.sender.take_tracks_cut(rig.slot), "{ending:?}");
        assert!(!rig.sender.take_tracks_cut(rig.slot), "taken once");
        assert_eq!(
            rig.sender.device().painter_epoch != painter,
            matches!(ending, Ending::Panicked | Ending::GpuFault),
            "{ending:?}: a tick that panicked or that the device refused, and no other, let the \
             painter go"
        );
        rig.clock.advance(INTERVAL * 3);
        assert_eq!(rig.executor.step().ticks, 0, "{ending:?}: the ticks ended");

        if matches!(ending, Ending::Hidden) {
            let _receipt = rig
                .sender
                .send(RasterCommand::Configure {
                    slot: rig.slot,
                    change: SlotChange::Visibility(SlotVisibility::Shown),
                })
                .expect("accepted");
            let _spring = rig.send_spring();
            assert_eq!(rig.counted(), (1, 0), "nobody looked");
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
        assert_eq!(rig.counted(), (1, 3), "{ending:?}: the tracks stood still");
        rig.clock.advance(INTERVAL);
        assert_eq!(
            rig.executor.step().ticks,
            1,
            "{ending:?}: the ticks run again"
        );
        rig.backend
            .script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
        rig.clock.advance(INTERVAL);
        assert_eq!(rig.executor.step().ticks, 0);
        let _spring = rig.send_spring();
        assert!(
            !rig.sender.take_tracks_cut(rig.slot),
            "{ending:?}: a frame was shown since"
        );
    }
}

/// A frame that shows its tracks at rest says so whatever was shown before it: ticks that a
/// hidden slot cut on their way, or nothing, where the frame that began the motion was not
/// shown. Until it is told, the owner keeps the track in its scene. It is told once, since a
/// render object may keep a settled track.
///
/// Red-check: report the rest only where a moving scene was held before the frame, and neither row is
/// told.
/// ```diff
/// src/executor/turn.rs
/// -        let spent = turn.show_tracks(frame, ending.status, &sampling);
/// +        let shown_moving = sampling.settles.filter(|_| previous.is_some());
/// +        let sampling = Sampling {
/// +            settles: shown_moving,
/// +            ..sampling
/// +        };
/// +        let spent = turn.show_tracks(frame, ending.status, &sampling);
/// ```
/// Red-check: report it in each frame, and it is told twice.
/// ```diff
/// src/executor/tracks.rs
/// -        let told = rests.is_some() && self.rest_told != rests;
/// +        let told = rests.is_some();
/// ```
#[test]
fn a_frame_that_shows_its_tracks_at_rest_says_so() {
    for hidden in [true, false] {
        let mut rig = rig();
        let start = rig.now();
        let spring = track(start);
        let show = |rig: &Rig, visibility| {
            let _receipt = rig
                .sender
                .send(RasterCommand::Configure {
                    slot: rig.slot,
                    change: SlotChange::Visibility(visibility),
                })
                .expect("accepted");
        };
        if hidden {
            let _spring = rig.send_spring();
            show(&rig, SlotVisibility::Hidden);
            assert_eq!(rig.executor.step().ticks, 0);
            show(&rig, SlotVisibility::Shown);
        } else {
            rig.backend
                .script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
            let cadence = TrackCadence::try_new(start, INTERVAL);
            let sent = rig.send(tracked_scene(&spring), cadence);
            assert_eq!(sent, FrameStatus::NotShown);
        }

        rig.clock.advance(Duration::from_secs(5));
        let at = rig.now();
        assert!(at > spring.settles_at(), "the spring rests by now");
        let sent = rig.send(tracked_scene(&spring), TrackCadence::try_new(at, INTERVAL));
        assert_eq!(sent, FrameStatus::Presented, "hidden before: {hidden}");
        let settled = rig.sender.take_track_settled(rig.slot);
        assert_eq!(
            settled.map(|settled| settled.at),
            Some(at),
            "hidden before: {hidden}"
        );
        let _ = rig.send(tracked_scene(&spring), TrackCadence::try_new(at, INTERVAL));
        assert_eq!(rig.sender.take_track_settled(rig.slot), None, "told once");
    }
}

/// Beside a motion without end the other tracks still tell when they came to rest, at a tick or in a
/// frame that shows it so, and the ticks go on: the scene as a whole never rests.
///
/// Red-check: report only when every track of the scene rests, and neither row is told.
/// ```diff
/// src/executor/turn.rs
/// -        let rests_at = (sampling.settles).and_then(|_| frame.scene.version().tracks_rest_at());
/// +        let rests_at = sampling.settles;
/// ```
/// Red-check: leave the report out of `show_tracks`, and the frame is not.
/// ```diff
/// src/executor/turn.rs
/// -        self.slot.tracks_rest(frame.stamp, sampling.at, rests_at);
/// ```
/// Red-check: report without a look at what was told, and the next frame tells it again.
/// ```diff
/// src/executor/tracks.rs
/// -        let told = rests.is_some() && self.rest_told != rests;
/// +        let told = rests.is_some();
/// ```
#[test]
fn a_track_that_rests_beside_an_endless_one_is_told_once() {
    for in_frame in [false, true] {
        let mut rig = rig();
        let start = rig.now();
        let spring = track(start);
        let round = RepeatTrack::try_new(start, Duration::from_secs(1), 0.0, 40.0);
        let endless = MotionTrack::from(round.expect("a round"));
        let turning = TransformTrack::translation(endless, endless);
        let scene = || {
            let layer = |track: &TransformTrack| {
                Layer::from(TransformLayer::tracked(Matrix4::IDENTITY, track.clone()))
            };
            let mut tree = LayerTree::new(layer(&turning));
            let _ = tree.push_child(tree.root(), layer(&spring));
            Scene::new(tree)
        };
        let cadence = TrackCadence::try_new(start, INTERVAL);
        assert_eq!(rig.send(scene(), cadence), FrameStatus::Presented);
        rig.clock.advance(INTERVAL);
        assert_eq!(rig.executor.step().ticks, 1);
        assert_eq!(rig.sender.take_track_settled(rig.slot), None, "on its way");

        rig.clock
            .advance(spring.settles_at().saturating_duration_since(rig.now()) + INTERVAL);
        if in_frame {
            let at = TrackCadence::try_new(rig.now(), INTERVAL);
            assert_eq!(rig.send(scene(), at), FrameStatus::Presented);
        } else {
            assert_eq!(rig.executor.step().ticks, 1);
        }
        let settled = rig.sender.take_track_settled(rig.slot).map(|told| told.at);
        assert!(
            settled.is_some_and(|at| at >= spring.settles_at()),
            "in a frame: {in_frame}: {settled:?}"
        );

        for _ in 0..3 {
            rig.clock.advance(INTERVAL);
            assert_eq!(rig.executor.step().ticks, 1, "the other goes on");
        }
        let _ = rig.send(scene(), TrackCadence::try_new(rig.now(), INTERVAL));
        assert_eq!(rig.sender.take_track_settled(rig.slot), None, "told once");
    }
}

/// A tick the device refused counts in its slot's run of faults like a frame: after two refused
/// lent scenes and a frame that presented nothing, a refused tick is the third and loses the
/// device, and a panic of that loss is the slot's held failure, in place of the tick's refusal.
///
/// Red-check: drop the panic of the call after a tick's draw and the slot holds the refusal.
/// ```diff
/// src/executor/tracks.rs
/// -        if let Some(payload) = after {
/// -            hold(&slot.inbox, SlotFailure::Panicked(payload), first);
/// -        }
/// +        drop(after);
/// ```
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
            &tracked_scene(&track(rig.now())),
            flui_engine::executor::FontReset::Keep,
        );
        assert!(matches!(lent, Err(Error::Gpu { .. })), "{lent:?}");
    }
    let start = rig.now();
    rig.backend
        .script_render(ScriptedAnswer::Answer(PresentOutcome::NoDamage));
    let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
    assert_eq!(
        rig.send(tracked_scene(&track(start)), Some(cadence)),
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
    assert_eq!(payload.text(), Some("scripted lose_device panic"));
    drop(payload);
}

/// The owner sends one frame of a spring to a raster thread and then does nothing for 80 ms, as
/// a UI thread blocked in a long build does. The thread draws the scene at every 120 Hz tick of
/// that time on its own: nine or ten frames one refresh apart, each at a different place.
///
/// The clock is the system's, so a host that suspends the raster thread for longer than a
/// refresh leaves a gap in one attempt; the test asks for one attempt in five without one.
///
/// Red-check: without `tick_due_in` in the thread's wait the thread sleeps until the next ring and
/// the frame's own render is the only one.
/// ```diff
/// src/executor/thread.rs
/// -        let tick = tick_due_in(&executor, shared, &mut owed);
/// +        let tick: Option<Duration> = None;
/// ```
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_raster_thread_draws_a_spring_while_the_owner_is_blocked() {
    draws_each_tick_of_a_blocked_owner(track, Duration::from_millis(80));
}

/// The owner sends one frame of a list that coasts at 4000 px a second and does nothing for 200 ms:
/// the thread shows the list at 24 or 25 places one refresh apart (ADR-0639 §3).
///
/// Red-check: have a scroll go nowhere.
/// ```diff
/// /crates/flui-layer/src/track/transform.rs
/// -                Matrix4::translation(by.dx, by.dy, 0.0)
/// +                Matrix4::translation(by.dx * 0.0, by.dy * 0.0, 0.0)
/// ```
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_raster_thread_scrolls_a_list_while_the_owner_is_blocked() {
    draws_each_tick_of_a_blocked_owner(coast, Duration::from_millis(200));
}

/// The content of a list laid out at 1000 px, on its way from `start` at 4000 px a second, with the
/// rows of 1000 px to come.
#[cfg(not(target_arch = "wasm32"))]
fn coast(start: TrackTime) -> TransformTrack {
    const STEP: Duration = Duration::from_millis(16);
    const SPEED: f64 = 4000.0;
    let samples: [TrackSample; 16] = std::array::from_fn(|step| TrackSample {
        value: SPEED * STEP.as_secs_f64() * f64::from(u32::try_from(step).expect("sixteen")),
        velocity: SPEED,
    });
    let path = PathTrack::try_new(start, STEP, samples).expect("a path");
    let scroll = ScrollTrack::new(
        path,
        1000.0,
        ScrollRange::new(0.0, 50_000.0),
        DevicePixelRatio::ONE,
        (1000.0, 2000.0),
    );
    TransformTrack::scrolled(Arc::new(scroll), Offset::new(0.0, -1.0))
}

/// Sends a frame of `track_from` to a raster thread, blocks the owner for so long, and holds that the
/// thread drew every tick of that time, each at a place further on.
#[cfg(not(target_arch = "wasm32"))]
fn draws_each_tick_of_a_blocked_owner(
    track_from: fn(TrackTime) -> TransformTrack,
    blocked: Duration,
) {
    use flui_foundation::SystemClock;

    const ATTEMPTS: usize = 5;

    let ticks = usize::try_from(blocked.as_nanos() / INTERVAL.as_nanos()).expect("some ticks");
    let far = |(x, y): (f64, f64)| x.hypot(y);
    let mut gaps = Vec::new();
    for _ in 0..ATTEMPTS {
        let backend = ScriptedSlots::new();
        let (handle, sender) =
            RasterExecutor::spawn(backend.clone(), Arc::new(SystemClock), || {}, None)
                .expect("the raster thread starts");
        let (slot, address, generation) = attach(&sender);
        let start = TrackTime::now(&SystemClock);
        let track = track_from(start);
        let cadence = TrackCadence::try_new(start, INTERVAL).expect("a cadence");
        let stamp = FrameStamp::new(address, FrameEpoch::ZERO.next(), generation);
        let _receipt = sender
            .send(frame(slot, stamp, tracked_scene(&track), Some(cadence)))
            .expect("the frame is accepted");

        // The owner is blocked: it sends nothing and drains nothing.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: an owner that is blocked does nothing for so long"
        )]
        std::thread::sleep(blocked);
        let end = TrackTime::now(&SystemClock);
        let sampled = backend
            .sampled()
            .into_iter()
            .map(|(_, at)| at)
            .filter(|at| *at <= cadence.tick_drawn_at(start.saturating_add(blocked)))
            .collect::<Vec<TrackTime>>();
        drop(sender);
        drop(handle);

        // Every draw is on the cadence, later than the one before, and somewhere new.
        let places = sampled
            .iter()
            .map(|at| track.matrix_at(*at).transform_point(0.0, 0.0))
            .collect::<Vec<(f64, f64)>>();
        for (pair, moved) in sampled.windows(2).zip(places.windows(2)) {
            assert!(pair[0] < pair[1], "{sampled:?}");
            assert_eq!(cadence.tick_drawn_at(pair[1]), pair[1], "{sampled:?}");
            assert!(far(moved[0]) < far(moved[1]), "{places:?}");
        }
        assert!(
            end < track.settles_at(),
            "the motion outlasts the blocked owner"
        );
        let steady = sampled
            .windows(2)
            .all(|pair| pair[1].saturating_duration_since(pair[0]) == INTERVAL);
        if steady && (ticks..=ticks + 1).contains(&sampled.len()) {
            return;
        }
        gaps.push(sampled.len());
    }
    panic!("no attempt of {ATTEMPTS} drew {ticks} frames or one more, one refresh apart: {gaps:?}");
}

/// A raster thread asks before each tick whether it has room, and draws none without.
/// It asks again for the one refused a quarter of a refresh later, and draws it then
/// where the window's frame had nothing to draw; the next one is due as ever. The one
/// the spring settles at is drawn without asking, since the owner is told of it. An
/// executor on the owner's thread, which draws a tick in a frame of the window's, asks
/// nothing.
///
/// Red-check: draw a tick whatever the answer, and the refused one is drawn.
/// ```diff
/// src/executor/tracks.rs
/// -            if !room {
/// +            if !room && false {
/// ```
/// Red-check: take a refused tick for passed, and its refresh shows nothing new.
/// ```diff
/// src/executor/tracks.rs
/// -        self.asks_again = Some(soon.min(self.drawn_after(self.cadence.tick_drawn_at(now))));
/// +        let _ = soon;
/// +        self.passed = self.cadence.tick_drawn_at(now);
/// ```
/// Red-check: keep it as due, and the thread asks for it again at each turn.
/// ```diff
/// src/executor/tracks.rs
/// -        self.asks_again = Some(soon.min(self.drawn_after(self.cadence.tick_drawn_at(now))));
/// +        let _ = soon;
/// ```
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_tick_without_room_is_asked_for_again_within_its_refresh() {
    use std::sync::atomic::AtomicBool;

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
        .send(frame(slot, stamp, tracked_scene(&track), Some(cadence)))
        .expect("the frame is accepted");
    eventually("drew the frame", || backend.renders().len() == 1);

    clock.advance(INTERVAL);
    eventually("asked for room", || refused.load(Ordering::SeqCst) == 1);
    // Several turns of the thread, which reads a clock that stands still again.
    stay_quiet_for(INTERVAL * 5);
    assert_eq!(backend.tick_asks(), [INTERVAL], "once at one time");
    assert_eq!(backend.renders().len(), 1, "the tick had no room");

    clock.advance(INTERVAL / 4);
    eventually("asked again", || refused.load(Ordering::SeqCst) == 2);
    room.store(true, Ordering::SeqCst);
    let quarter = INTERVAL / 4;
    for (later, tick, asks) in [
        (quarter, 1, 3),
        (INTERVAL.saturating_sub(quarter * 2), 2, 4),
    ] {
        let drawn = backend.renders().len();
        clock.advance(later);
        eventually("drew the tick", || backend.renders().len() == drawn + 1);
        let (_, at) = *backend.sampled().last().expect("a render");
        assert_eq!(at, start.saturating_add(INTERVAL * tick));
        assert_eq!(backend.tick_asks().len(), asks);
    }

    room.store(false, Ordering::SeqCst);
    let settles = (track.settles_at()).saturating_duration_since(TrackTime::now(&clock));
    clock.advance(settles + INTERVAL);
    eventually("drew the scene at rest", || backend.renders().len() == 4);
    assert_eq!(backend.tick_asks().len(), 4, "the last tick asks nobody");
    eventually("told the owner", || {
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
/// Red-check: tell the window of no tick's end, and the hidden one keeps its room.
/// ```diff
/// src/executor/tracks.rs
/// -            shared.ask_backend(&mut caught, || backend.tick_not_presented(slot.id));
/// ```
/// Red-check: end the ticks at the panic alone, and the next frame draws no damage.
/// ```diff
/// src/executor/tracks.rs
/// -                hold_panic(&slot.inbox, caught, first);
/// -                slot.owe_full(RESET);
/// +                hold_panic(&slot.inbox, caught, first);
/// ```
/// Red-check: keep the panic of the notice without a word, and the owner sleeps over it.
/// ```diff
/// src/executor/tracks.rs
/// -        tick_result.told |=
/// -            after.is_some() || caught.is_held() || slot.inbox.lock().left_out.is_held();
/// +        tick_result.told |= after.is_some() || slot.inbox.lock().left_out.is_held();
/// ```
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_tick_with_room_ends_by_its_present_or_a_notice() {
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
        (tracked_scene(&track(start)), Some(cadence))
    };
    let take_panic = || {
        let failure = std::cell::RefCell::new(None);
        eventually("held the panic", || {
            let held = sender.take_failure(slot);
            let holds = held.is_some();
            *failure.borrow_mut() = held;
            holds
        });
        let Some(SlotFailure::Panicked(payload)) = failure.into_inner() else {
            panic!("the panic is held for the owner");
        };
        drop(payload);
    };
    let ended = || {
        let told = |call: &SlotCall| matches!(call, SlotCall::TickNotPresented(_));
        backend.calls().iter().filter(|call| told(call)).count()
    };
    send(spring());
    eventually("drew the frame", || backend.renders().len() == 1);
    clock.advance(INTERVAL);
    eventually("drew a tick", || backend.renders().len() == 2);
    backend.script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    clock.advance(INTERVAL);
    eventually("told the end of a hidden tick", || ended() == 1);
    assert_eq!(backend.renders().len(), 3);

    send(spring());
    eventually("drew the next frame", || backend.renders().len() == 4);
    backend.answer_tick_room_with(|| panic!("the window's answer"));
    clock.advance(INTERVAL);
    take_panic();
    assert_eq!((backend.renders().len(), ended()), (4, 1), "no tick");

    let at_rest = Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY));
    send((Scene::new(LayerTree::new(at_rest)), None));
    eventually("drew the frame at rest", || backend.renders().len() == 5);
    let (_, damage) = backend.renders()[4];
    assert!(matches!(damage, DamageRegion::Full(_)), "{damage:?}");

    backend.answer_tick_room_with(|| true);
    send(spring());
    eventually("drew the last frame", || backend.renders().len() == 6);
    backend.panic_in_next_tick_end();
    backend.script_render(ScriptedAnswer::Answer(PresentOutcome::NoDamage));
    clock.advance(INTERVAL);
    eventually("woke the owner for the panic of the notice", || {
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
/// Red-check: with a tick's draw left out of the turn's draws the deadline stays at the frame's time
/// while the ticks keep drawing.
/// ```diff
/// src/executor.rs
/// -            drew |= serviced.rendered || ticked.rendered;
/// +            drew |= serviced.rendered;
/// ```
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

/// Glyphs left out of a scene whose tracks still move come with its next tick, so its owner is
/// asked for no frame (ADR-0511 §2). The tick that shows the tracks at rest is the last: glyphs it
/// leaves out are the owner's to ask for, and it wakes the owner.
///
/// Red-check: ask for a moving scene's frame too, and the frame does.
/// ```diff
/// src/executor/turn.rs
/// -                ending.owes_redraw.filter(|_| sampling.moving.is_none()),
/// +                ending.owes_redraw,
/// ```
/// Red-check: ask for a moving scene's tick too, and the first tick does.
/// ```diff
/// src/executor/tracks.rs
/// -                        owes_redraw.filter(|_| rests),
/// +                        owes_redraw,
/// ```
/// Red-check: ask for no tick's glyphs, and the resting one leaves them out for good.
/// ```diff
/// src/executor/tracks.rs
/// -                        owes_redraw.filter(|_| rests),
/// +                        owes_redraw.filter(|_| false),
/// ```
#[test]
fn glyphs_left_out_of_a_moving_scene_ask_for_a_frame_once_it_rests() {
    let mut rig = rig();
    rig.backend.leave_glyphs_out([true, true, true]);
    let _spring = rig.send_spring();
    assert!(!rig.sender.take_redraw_owed(rig.slot), "a tick is due");
    rig.clock.advance(INTERVAL);
    assert_eq!(rig.executor.step().ticks, 1);
    assert!(!rig.sender.take_redraw_owed(rig.slot), "so is another");

    let woken = rig.wakes.load(Ordering::SeqCst);
    rig.clock.advance(Duration::from_secs(5));
    assert_eq!(rig.executor.step().ticks, 1);
    assert_eq!(rig.executor.next_track_tick(), None, "at rest");
    assert!(rig.sender.take_redraw_owed(rig.slot), "no tick is due");
    assert_eq!(rig.wakes.load(Ordering::SeqCst), woken + 1);
}

/// A tick that is drawn without a list whose recording panicked wakes its owner for the panic,
/// which is no failure of the slot, and the ticks go on (ADR-0540 §5). Once it is taken, a tick
/// wakes nobody.
///
/// Red-check: leave the panic held out of what `RasterExecutor::tick` tells the owner of and nobody
/// is woken.
/// ```diff
/// src/executor/tracks.rs
/// -        tick_result.told |=
/// -            after.is_some() || caught.is_held() || slot.inbox.lock().left_out.is_held();
/// +        tick_result.told |= after.is_some() || caught.is_held();
/// ```
#[test]
fn a_panic_a_tick_was_drawn_without_wakes_the_owner() {
    let mut rig = rig();
    let _spring = rig.send_spring();
    let woken = rig.wakes.load(Ordering::SeqCst);
    rig.backend.leave_an_entry_out("a list panicked");
    rig.clock.advance(INTERVAL);
    assert_eq!(rig.executor.step().ticks, 1);
    assert_eq!(rig.wakes.load(Ordering::SeqCst), woken + 1);
    assert!(rig.sender.take_failure(rig.slot).is_none());
    let caught = rig.sender.take_left_out_panic(rig.slot).expect("the panic");
    assert_eq!(caught.text(), Some("a list panicked"));
    drop(caught);

    rig.clock.advance(INTERVAL);
    assert_eq!(rig.executor.step().ticks, 1);
    assert_eq!(rig.wakes.load(Ordering::SeqCst), woken + 1);
}
