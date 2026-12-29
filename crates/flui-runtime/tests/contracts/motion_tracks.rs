//! What a frame says of its scene's motion tracks (ADR-0439 §3, §4): when it is seen, and where
//! a pointer finds them after it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_animation::SpringDescription;
use flui_foundation::geometry::Offset;
use flui_foundation::{FrameEpoch, ManualClock, MonotonicClock, PresentationAddress};
use flui_interaction::events::{PointerEvent, PointerKind, make_down_event, make_move_event};
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::{ScenePublication, SceneVersionId, TrackCadence, TrackTime};
use flui_objects::TranslationFraction;
use flui_platform::{FrameRequest, RefreshPeriod};
use flui_protocol::wait::{ClearedBy, UnsettledReason};
use flui_runtime::pump::SampledClock;
use flui_runtime::settledness::Unsettled;
use flui_runtime::sink::{
    FrameSettlement, FrameSink, Settled, SubmitVerdict, TracksDrawn, TracksRedraw,
};
use flui_runtime::ui_runtime::{DEFAULT_REFRESH_PERIOD, TurnDue, UiRuntime};
use flui_view::prelude::*;
use flui_view::{LifecycleContext, RebuildHandle, RebuildReason};
use flui_widgets::{
    AnimatedSlide, Listener, MotionBuilder, MouseRegion, Positioned, SizedBox, Stack,
};

/// The cadence each scene was published with, and what the sink answers of the tracks in each
/// frame.
pub(super) struct Cadences(pub(super) Vec<Option<TrackCadence>>, pub(super) TracksDrawn);

impl FrameSink for Cadences {
    fn surface_size(&mut self) -> (u32, u32) {
        (400, 80)
    }

    fn submit(
        &mut self,
        _epoch: flui_foundation::FrameEpoch,
        publication: ScenePublication,
    ) -> SubmitVerdict {
        self.0.push(publication.cadence);
        SubmitVerdict::Presented
    }

    fn draw_tracks(&mut self, _at: TrackTime) -> TracksDrawn {
        self.1
    }
}

/// A box of 20 by 20 at the top left that slides to `offset` widths from there, counts the
/// presses it gets and knows whether a mouse is over it, and whether its runtime asked for the
/// next frame.
#[derive(Clone, Default, StatefulView)]
pub(super) struct Slid {
    asked: Arc<AtomicBool>,
    offset: Rc<Cell<f64>>,
    presses: Rc<Cell<u32>>,
    hovered: Rc<Cell<bool>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

impl Slid {
    /// The box in a runtime on `host`'s time that ran the first frame, and the frame in which
    /// it begins to slide, a refresh later.
    pub(super) fn sliding(&self, host: &ManualClock, sink: &mut Cadences) -> UiRuntime {
        let asked = Arc::clone(&self.asked);
        let mut runtime = crate::owner_publication::runtime_with_wake_on(
            Arc::new(move || asked.store(true, Ordering::Relaxed)),
            flui_scheduler::ClockSource::Manual(host.clone()),
        );
        runtime.attach_root_widget(self).expect("the root attaches");
        let _ = runtime.pump(&mut host.clone(), sink);
        self.offset.set(10.0);
        let rebuild = self.rebuild.borrow().clone().expect("the root is built");
        rebuild.schedule(RebuildReason::StateChange);
        host.advance(DEFAULT_REFRESH_PERIOD);
        self.asked.store(false, Ordering::Relaxed);
        let _ = runtime.pump(&mut host.clone(), sink);
        runtime
    }
}

pub(super) struct SlidState(Rc<RefCell<Option<RebuildHandle>>>);

impl StatefulView for Slid {
    type State = SlidState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> SlidState {
        SlidState(Rc::clone(&self.rebuild))
    }
}

impl ViewState<Slid> for SlidState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.0.replace(Some(ctx.rebuild_handle()));
    }

    fn build(&self, view: &Slid, _ctx: &dyn BuildContext) -> impl IntoView {
        let presses = Rc::clone(&view.presses);
        let (entered, left) = (Rc::clone(&view.hovered), Rc::clone(&view.hovered));
        let spring = SpringDescription::with_damping_ratio(1.0, 64.0, 1.0).expect("a spring");
        let slide = AnimatedSlide::new(TranslationFraction::new(view.offset.get(), 0.0))
            .spring(spring)
            .child(
                Listener::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_pointer_down(move |_, _| presses.set(presses.get() + 1))
                    .child(
                        MouseRegion::new()
                            .on_enter(move |_, _, _| entered.set(true))
                            .on_exit(move |_, _, _| left.set(false))
                            .child(SizedBox::new(20.0, 20.0)),
                    ),
            );
        Stack::new((Positioned::new(slide).left(0.0).top(0.0),))
    }
}

/// The cadence of a window's tracks starts at the frame's time, and holds that time until the
/// refresh the frame is seen at, where its request names one: the raster side draws the tracks
/// as the frame's animations are, whenever before that refresh it gets to it.
///
/// Red-check: drop the request's target, and the first cadence holds nothing.
/// ```diff
/// src/ui_runtime/frame.rs
/// -            (presentation.frame_seen_at).set(request.and_then(|request| request.target_present));
/// +            (presentation.frame_seen_at).set(None);
/// ```
#[test]
fn a_frame_states_when_its_tracks_are_seen() {
    const REFRESH: Duration = DEFAULT_REFRESH_PERIOD;

    let host = ManualClock::new();
    let mut runtime = crate::owner_publication::runtime_on_manual_clock(&host);
    runtime
        .attach_root_widget(&SizedBox::new(20.0, 20.0))
        .expect("the root attaches");
    let id = runtime.presentation_id();
    let mut sink = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let start = host.now();
    let at = |refreshes: u32| start + REFRESH * refreshes;
    let time = |instant| TrackTime::from_nanos(crate::event_at(&host, instant).as_nanos());

    for (follows, seen) in [(1, Some(3)), (2, None)] {
        let request = FrameRequest::new(crate::event_at(&host, at(follows)));
        runtime.note_frame_request(
            id,
            match seen {
                Some(seen) => request.target_present(crate::event_at(&host, at(seen))),
                None => request,
            },
        );
        runtime.mark_primary_needs_full_repaint();
        let mut started = flui_runtime::pump::SampledClock(at(follows + 1));
        let _ = runtime.pump(&mut started, &mut sink);
        let cadence = TrackCadence::try_new(time(at(follows)), REFRESH).expect("a cadence");
        let expected = seen.map_or(cadence, |seen| cadence.seen_at(time(at(seen))));
        assert_eq!(sink.0.pop(), Some(Some(expected)), "{seen:?}");
    }
}

/// While a track moves, a window whose tracks are due at another interval from now on submits its
/// scene again with that one, though nothing in it changed: the raster side draws them at the
/// interval of the scene it has. A frame that keeps to no refresh changes nothing of theirs, and
/// neither does another measure of one rate, until it is far from what the scene states. A window
/// whose tracks rest has no use for another scene.
///
/// Red-check: leave the scene as it is, and only the first frames submit one.
/// ```diff
/// src/ui_runtime/display.rs
/// -            Self::mark_root_needs_paint(presentation);
/// ```
/// Red-check: take a frame that tells no interval of its own for one at each refresh, and the
/// fifth submits one.
/// ```diff
/// src/presentation/window_pace.rs
/// -        tracks.or_else(|| self.interval())
/// +        self.interval()
/// ```
/// Red-check: compare the interval with that of the frame before, and the fourth does not.
/// ```diff
/// src/ui_runtime/display.rs
/// -        if presentation.pace.tells(request) {
/// +        let before = track_interval_of(presentation);
/// +        if presentation.pace.tells(request) {
///              Self::sample_pointers_each(presentation, interval_of(presentation));
///          }
/// -        Self::restate_track_interval(presentation);
/// +        if presentation.tracks_move_each().is_some()
/// +            && is_another_rate(before, track_interval_of(presentation))
/// +        {
/// +            Self::mark_root_needs_paint(presentation);
/// +        }
/// ```
/// Red-check: look at no settle time, and the last submits one.
/// ```diff
/// src/presentation/tracks.rs
/// -        let (stated, _) = self.tracks_on_their_way()?;
/// +        let stated = self.tracks_stated.get()?;
/// ```
#[test]
fn another_interval_restates_the_cadence() {
    let host = ManualClock::new();
    let mut sink = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let slid = Slid::default();
    let mut runtime = slid.sliding(&host, &mut sink);
    let period = |micros| RefreshPeriod::try_from(Duration::from_micros(micros)).expect("a period");
    let mut frame = |told: fn(FrameRequest, RefreshPeriod) -> FrameRequest, micros, after| {
        host.advance(after);
        sink.0.clear();
        let request = FrameRequest::new(crate::event_at(&host, host.now()));
        runtime.note_frame_request(runtime.presentation_id(), told(request, period(micros)));
        let _ = runtime.pump(&mut host.clone(), &mut sink);
        let stated = sink.0.iter().flatten().map(TrackCadence::interval);
        stated.collect::<Vec<Duration>>()
    };
    let each = FrameRequest::interval;
    let tracks_alone = FrameRequest::track_interval;
    let none = |request, _| request;
    let states = |micros| vec![Duration::from_micros(micros)];

    let soon = DEFAULT_REFRESH_PERIOD;
    assert_eq!(frame(each, 8_000, soon), states(8_000));
    assert_eq!(frame(each, 8_000, soon), []);
    assert_eq!(frame(each, 8_300, soon), [], "another measure of one rate");
    assert_eq!(frame(each, 8_600, soon), states(8_600), "which went on");
    assert_eq!(frame(tracks_alone, 8_600, soon), []);
    assert_eq!(frame(each, 8_600, soon), []);
    assert_eq!(frame(none, 8_600, soon), [DEFAULT_REFRESH_PERIOD]);
    assert_eq!(frame(tracks_alone, 8_000, soon), states(8_000));
    assert_eq!(frame(each, 16_000, Duration::from_secs(5)), [], "at rest");
}

/// An application is not settled while a track moves, though its tree asks for no frame: the
/// track is a ticker of its window that ends when it rests.
///
/// Red-check: leave `tracks_rest` out of `UiRuntime::unsettled`.
/// ```diff
/// src/ui_runtime/unsettled.rs
/// -                            into.deadline(UnsettledReason::Ticker, window, rest);
/// ```
#[test]
fn a_track_on_its_way_keeps_the_application_unsettled() {
    let host = ManualClock::new();
    let mut sink = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let runtime = Slid::default().sliding(&host, &mut sink);
    let tickers = || {
        let mut unsettled = Unsettled::new(host.now());
        runtime.unsettled(&mut unsettled);
        let tickers = unsettled
            .causes()
            .filter(|cause| cause.reason == UnsettledReason::Ticker);
        tickers.cloned().collect::<Vec<_>>()
    };
    let moving = tickers();
    let [track] = moving.as_slice() else {
        panic!("one track moves: {moving:?}");
    };
    assert_eq!(track.cleared_by, ClearedBy::Deadline);
    assert!(track.window.is_some());
    let rest = track.due_in_ms.expect("the track rests");
    host.advance(Duration::from_millis(rest - 2));
    assert_eq!(tickers().len(), 1, "about to rest");
    host.advance(Duration::from_millis(3));
    assert_eq!(tickers(), [], "at rest");
}

/// The application is unsettled until the window shows the track at rest: the time the track
/// settles at falls between two ticks, and until the later one is drawn the picture is of the
/// track on its way.
///
/// Red-check: end at the time the track settles.
/// ```diff
/// src/presentation/tracks.rs
/// -        let rest = stated.cadence.shows_rest_from(stated.settles);
/// +        let rest = stated.settles;
/// ```
#[test]
fn a_track_is_on_its_way_until_the_tick_that_shows_it_at_rest() {
    let host = ManualClock::new();
    let mut sink = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let runtime = Slid::default().sliding(&host, &mut sink);
    let cadence = sink.0.pop().flatten().expect("the slide states a cadence");
    let moves = || {
        let mut unsettled = Unsettled::new(host.now());
        runtime.unsettled(&mut unsettled);
        unsettled
            .causes()
            .any(|cause| cause.reason == UnsettledReason::Ticker)
    };
    let instant = Duration::from_nanos(1);
    let resting = (0..500).find(|_| {
        host.advance(cadence.interval().saturating_sub(instant));
        let moved = moves();
        host.advance(instant);
        assert!(moved, "the slide ended between two ticks");
        !moves()
    });
    assert!(resting.is_some(), "the slide rests");
}

/// A machine that begins to save energy, or ends it, has the window draw a frame while a track
/// moves, with which the host tells the other interval: an owner at rest would ask for none.
///
/// Red-check: ask for no frame.
/// ```diff
/// src/ui_runtime/preferences.rs
/// -            let tracks_wait = saver_changed && presentation.tracks_move_each().is_some();
/// +            let tracks_wait = false;
/// ```
/// Red-check: ask for one also where every track rests.
/// ```diff
/// src/ui_runtime/preferences.rs
/// -            let tracks_wait = saver_changed && presentation.tracks_move_each().is_some();
/// +            let tracks_wait = saver_changed;
/// ```
#[test]
fn tracks_on_their_way_ask_for_the_frame_that_tells_of_saved_energy() {
    let host = ManualClock::new();
    let mut sink = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let slid = Slid::default();
    let runtime = slid.sliding(&host, &mut sink);
    let saves = |saves| {
        slid.asked.store(false, Ordering::Relaxed);
        runtime.apply_system_preferences_for_test(
            flui_platform::SystemPreferences::default().with_energy_saver(saves),
        );
        slid.asked.load(Ordering::Relaxed)
    };
    assert!(!saves(None), "nothing changed");
    assert!(saves(Some(true)));
    assert!(!saves(Some(true)));
    assert!(saves(Some(false)));
    host.advance(Duration::from_secs(5));
    assert!(!saves(Some(true)), "every track rests");
}

/// Another wish for the smoothing of text has the window draw a frame, with which its text takes
/// the other stripes; the same wish again asks for none.
///
/// Red-check: leave the wish out of what asks for a frame in `apply_preferences`.
/// ```diff
/// src/ui_runtime/preferences.rs
/// -            if motion_changed || tracks_wait || smoothing_changed {
/// +            if motion_changed || tracks_wait {
/// ```
#[test]
fn another_smoothing_of_text_asks_for_a_frame() {
    use flui_platform::TextSmoothing;

    let host = ManualClock::new();
    let mut sink = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let slid = Slid::default();
    let runtime = slid.sliding(&host, &mut sink);
    host.advance(Duration::from_secs(5));
    let asks = |preferences| {
        slid.asked.store(false, Ordering::Relaxed);
        runtime.apply_system_preferences_for_test(preferences);
        slid.asked.load(Ordering::Relaxed)
    };
    let untold = flui_platform::SystemPreferences::default;
    let grays = || untold().with_text_smoothing(TextSmoothing::Grayscale);
    assert!(!asks(untold()), "nothing changed");
    assert!(asks(grays()));
    assert!(!asks(grays()));
    assert!(asks(untold()));
}

/// Where the window's frames move the tracks a press finds them where the last frame drew them,
/// however long ago that was: with its own scene, or by the scene drawn again, unless that
/// failed. A draw that moved nothing on the screen counts for the press and not as a present,
/// which would leave the loop to a display that paces nothing. Where the raster side moves them
/// by its clock the press finds them where the clock has them.
///
/// Red-check: read the cadence's newest tick everywhere, and the first and the fourth row miss
/// the box.
/// ```diff
/// src/presentation/tracks.rs
/// -        if redrawn || matches!(self.tracks_shown.get(), TracksShown::On(_)) {
/// -            self.tracks_shown.set(TracksShown::At(at));
/// -        }
/// ```
/// Red-check: take the tracks to stand at the time of a frame that could not draw them again,
/// and the fourth row misses.
/// ```diff
/// src/presentation/tracks.rs
/// -        if redrawn || matches!(self.tracks_shown.get(), TracksShown::On(_)) {
/// +        if true {
/// ```
/// Red-check: answer `Unchanged` as a present, and the third row says so.
/// ```diff
/// src/ui_runtime/tracks.rs
/// -                (redraw == TracksRedraw::Presented, moving)
/// +                (redraw != TracksRedraw::NotDrawn, moving)
/// ```
#[test]
fn a_press_finds_the_tracks_where_the_last_frame_drew_them() {
    use TracksRedraw::{NotDrawn, Presented, Unchanged};

    const LONG: Duration = Duration::from_millis(400);
    let again = |redraw| TracksDrawn::InFrame {
        redraw,
        moving: true,
    };

    // What the sink answers, whether a second frame runs later, and whether the box is still
    // where it began for a press later yet.
    for (tracks, second, at_start) in [
        (again(NotDrawn), None, true),
        (again(NotDrawn), Some(again(Presented)), false),
        (again(NotDrawn), Some(again(Unchanged)), false),
        (again(NotDrawn), Some(again(NotDrawn)), true),
        (TracksDrawn::OnCadence, None, false),
    ] {
        let host = ManualClock::new();
        let root = Slid::default();
        let mut sink = Cadences(Vec::new(), tracks);
        let mut runtime = root.sliding(&host, &mut sink);
        let wants_next = matches!(tracks, TracksDrawn::InFrame { .. });
        let asked = root.asked.load(Ordering::Relaxed);
        assert_eq!(asked, wants_next, "{tracks:?}");

        // The owner stands still for most of the spring.
        host.advance(LONG);
        if let Some(second) = second {
            sink.1 = second;
            let presented = runtime.pump(&mut host.clone(), &mut sink).presented();
            assert_eq!(presented, second == again(Presented), "{second:?}");
        }
        host.advance(LONG);
        let down = make_down_event(Offset::new(10.0, 10.0), PointerKind::Touch);
        let mut down = down.expect("a finite position");
        let PointerEvent::Down(button) = &mut down else {
            panic!("a press: {down:?}");
        };
        button.sample.time = crate::event_at(&host, host.now());
        let press = flui_platform::PlatformInput::Pointer(down);
        runtime.enter(|runtime| runtime.handle_input_addressed(runtime.presentation_id(), press));
        let found = root.presses.get() == 1;
        assert_eq!(found, at_start, "{tracks:?}, then {second:?}");
    }
}

/// A frame that has nothing new but the time moves the hover with the tracks it draws: a box
/// that slid from under a still mouse is left in the frame that shows it elsewhere, not in the
/// one after.
///
/// Red-check: move the tracks after the hover is refreshed in `UiRuntime::render_frame`, and the
/// box is still hovered where it was.
/// ```diff
/// src/ui_runtime/frame.rs
/// -        hover_panic.contain(|| {
/// -            let moved;
/// -            (moved, tracks_move) = self.draw_tracks(producer, frame_time, sink);
/// -            presented |= moved;
/// -        });
/// @@
/// -            hover_panic.absorb(Self::refresh_hover_of(presentation));
/// -        }
/// +            hover_panic.absorb(Self::refresh_hover_of(presentation));
/// +        }
/// +        hover_panic.contain(|| {
/// +            let moved;
/// +            (moved, tracks_move) = self.draw_tracks(producer, frame_time, sink);
/// +            presented |= moved;
/// +        });
/// ```
#[test]
fn a_hover_ends_in_the_frame_that_moves_the_box_away() {
    let host = ManualClock::new();
    let root = Slid::default();
    let mut sink = Cadences(
        Vec::new(),
        TracksDrawn::InFrame {
            redraw: TracksRedraw::Presented,
            moving: true,
        },
    );
    let mut runtime = root.sliding(&host, &mut sink);
    let over = make_move_event(Offset::new(10.0, 10.0), PointerKind::Mouse);
    let over = flui_platform::PlatformInput::Pointer(over.expect("a finite position"));
    runtime.enter(|runtime| runtime.handle_input_addressed(runtime.presentation_id(), over));
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    assert!(root.hovered.get(), "the box begins under the mouse");

    host.advance(Duration::from_millis(800));
    let scenes = sink.0.len();
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    assert_eq!(sink.0.len(), scenes, "the frame has no scene of its own");
    assert!(!root.hovered.get(), "the box slid away");
}

/// A sink that holds the frames of a host whose frames alone move the tracks, up to two, until the
/// test settles each: its epoch, its scene and the time it shows the tracks at.
#[derive(Default)]
struct HeldFrames(VecDeque<(FrameEpoch, SceneVersionId, TrackTime)>);

impl HeldFrames {
    /// Settles the frame submitted first with `verdict`, and answers what it was.
    fn settle(
        &mut self,
        runtime: &mut UiRuntime,
        verdict: SubmitVerdict,
    ) -> (SceneVersionId, TrackTime) {
        let (epoch, scene, at) = self.0.pop_front().expect("a frame is held");
        let address = PresentationAddress {
            ui_runtime_id: runtime.id(),
            presentation_id: runtime.presentation_id(),
        };
        let settled = runtime.settle_frame(FrameSettlement::new(address, epoch, verdict));
        assert_eq!(settled, Settled::Applied);
        (scene, at)
    }
}

impl FrameSink for HeldFrames {
    fn surface_size(&mut self) -> (u32, u32) {
        (400, 80)
    }

    fn in_flight_limit(&mut self) -> NonZeroUsize {
        const { NonZeroUsize::new(2).expect("two frames") }
    }

    fn submit(&mut self, epoch: FrameEpoch, publication: ScenePublication) -> SubmitVerdict {
        let at = publication
            .cadence
            .map_or(TrackTime::REST, |cadence| cadence.anchor());
        self.0.push_back((epoch, publication.scene.id(), at));
        SubmitVerdict::Queued
    }
}

/// Two boxes on a runtime whose frames alone move the tracks, at rest and drawn.
fn boxes(host: &ManualClock) -> (UiRuntime, HeldFrames, [Slid; 2]) {
    let mut runtime = crate::owner_publication::runtime_with(
        Arc::new(|| {}),
        flui_scheduler::ClockSource::Manual(host.clone()),
        |services| services.with_floor_owed(|_| false).with_tracks_in_frames(),
    );
    let boxes = [Slid::default(), Slid::default()];
    runtime
        .attach_root_widget(&Stack::new((boxes[0].clone(), boxes[1].clone())))
        .expect("the root attaches");
    let mut sink = HeldFrames::default();
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    sink.settle(&mut runtime, SubmitVerdict::Presented);
    (runtime, sink, boxes)
}

/// Has the box slide from the next frame on.
fn slide(slid: &Slid) {
    slid.offset.set(10.0);
    let rebuild = slid.rebuild.borrow().clone().expect("the box is built");
    rebuild.schedule(RebuildReason::StateChange);
}

/// Where frames alone move the tracks, each frame at a later time publishes the scene again, and
/// one at the same time, or after the one that shows them at rest, has nothing to show. While the
/// sink is full the slide is listed as waiting for it.
#[test]
fn frames_that_alone_move_the_tracks_publish_the_scene_at_each_later_time() {
    let host = ManualClock::new();
    let (mut runtime, mut sink, [slid, resting]) = boxes(&host);
    slide(&slid);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    let (scene, began) = sink.settle(&mut runtime, SubmitVerdict::Presented);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    assert!(sink.0.is_empty(), "no time has passed");
    let mut half = Unsettled::new(host.now());
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Frame);

    for _ in 0..3 {
        host.advance(DEFAULT_REFRESH_PERIOD);
        let _ = runtime.pump(&mut host.clone(), &mut sink);
    }
    assert_eq!(sink.0.len(), 2, "no more than the sink holds");
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Nothing);
    let waits = half.causes().any(|cause| {
        cause.reason == UnsettledReason::Ticker && cause.cleared_by == ClearedBy::Outside
    });
    assert!(waits, "the box is still on its way: {half:?}");
    for refreshes in 1..=2 {
        let (again, at) = sink.settle(&mut runtime, SubmitVerdict::Presented);
        assert_eq!(again, scene, "nothing is painted");
        assert_eq!(at, began.saturating_add(DEFAULT_REFRESH_PERIOD * refreshes));
    }
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Frame);

    host.advance(Duration::from_secs(5));
    for _ in 0..2 {
        let _ = runtime.pump(&mut host.clone(), &mut sink);
        assert_eq!(
            sink.0.len(),
            1,
            "the frame that shows it at rest is the last"
        );
        host.advance(DEFAULT_REFRESH_PERIOD);
        // A build that changes nothing has the next frame run.
        let rebuild = resting.rebuild.borrow().clone().expect("the box is built");
        rebuild.schedule(RebuildReason::StateChange);
    }
}

/// A box that came to rest is told by the frame that shows it so, though another is still on its
/// way: the scene is painted again without its track.
#[test]
fn a_box_at_rest_is_told_while_another_still_slides() {
    let host = ManualClock::new();
    let (mut runtime, mut sink, [first, second]) = boxes(&host);
    slide(&first);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    sink.settle(&mut runtime, SubmitVerdict::Presented);
    // Nearly all of the spring of the first.
    host.advance(Duration::from_millis(1000));
    slide(&second);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    let (both, _) = sink.settle(&mut runtime, SubmitVerdict::Presented);
    let mut painted = Vec::new();
    let mut half = Unsettled::new(host.now());
    while runtime.turn_due(&mut half) == TurnDue::Frame {
        host.advance(Duration::from_millis(100));
        let _ = runtime.pump(&mut host.clone(), &mut sink);
        let (scene, _) = sink.settle(&mut runtime, SubmitVerdict::Presented);
        if scene != *painted.last().unwrap_or(&both) {
            painted.push(scene);
        }
        assert!(painted.len() < 3, "each box is told once");
    }
    assert_eq!(painted.len(), 2, "once without each of the tracks");
}

/// A window that refuses a frame is offered no other for the tracks of its scene.
#[test]
fn a_refused_scene_is_not_published_again_for_its_tracks() {
    let host = ManualClock::new();
    let (mut runtime, mut sink, [slid, _]) = boxes(&host);
    slide(&slid);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    sink.settle(&mut runtime, SubmitVerdict::Refused);
    host.advance(DEFAULT_REFRESH_PERIOD);
    let mut half = Unsettled::new(host.now());
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Nothing, "{half:?}");
}

/// A refusal is of its own frame: the tracks of the one submitted after it move on once that is
/// drawn.
///
/// Red-check: forget the tracks whichever frame was refused.
/// ```diff
/// src/presentation/tracks.rs
/// -            .is_some_and(|stated| stated.in_frames && stated.epoch == epoch)
/// +            .is_some_and(|stated| stated.in_frames)
/// ```
#[test]
fn a_refused_frame_leaves_the_tracks_of_the_one_after_it() {
    let host = ManualClock::new();
    let (mut runtime, mut sink, [slid, _]) = boxes(&host);
    slide(&slid);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    host.advance(DEFAULT_REFRESH_PERIOD);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    assert_eq!(sink.0.len(), 2, "two frames of the slide");
    sink.settle(&mut runtime, SubmitVerdict::Refused);
    sink.settle(&mut runtime, SubmitVerdict::Presented);
    host.advance(DEFAULT_REFRESH_PERIOD);
    let mut half = Unsettled::new(host.now());
    assert_eq!(runtime.turn_due(&mut half), TurnDue::Frame, "{half:?}");
}

/// The time of a frame is the one it is pumped with, wherever the clock has got to by then.
///
/// Red-check: compare with the clock's reading in `tracks_moved`.
/// ```diff
/// src/presentation/tracks.rs
/// -                .is_some_and(|stated| stated.cadence.anchor() < at)
/// +                .is_some_and(|stated| {
/// +                    stated.cadence.anchor() < TrackTime::now(self.clock().source())
/// +                })
/// ```
#[test]
fn a_frame_moves_the_tracks_to_its_own_time() {
    let host = ManualClock::new();
    let (mut runtime, mut sink, [slid, _]) = boxes(&host);
    let mut frame = SampledClock(host.now());
    slide(&slid);
    let _ = runtime.pump(&mut frame, &mut sink);
    sink.settle(&mut runtime, SubmitVerdict::Presented);
    host.advance(Duration::from_millis(1));
    let _ = runtime.pump(&mut frame, &mut sink);
    assert!(sink.0.is_empty(), "the same picture");
    frame.0 += DEFAULT_REFRESH_PERIOD;
    let _ = runtime.pump(&mut frame, &mut sink);
    assert_eq!(sink.0.len(), 1, "a frame ahead of the clock");
}

/// What a runtime will not dispatch it does not take: the application the window stands over goes
/// on with it.
#[test]
fn a_runtime_that_hears_no_pointer_takes_none() {
    let (host, mut sink) = (
        ManualClock::new(),
        Cadences(Vec::new(), TracksDrawn::OnCadence),
    );
    let runtime = Slid::default().sliding(&host, &mut sink);
    let address = runtime.presentation_id();
    let press = make_down_event(Offset::new(10.0, 10.0), PointerKind::Mouse).expect("finite");
    assert!(runtime.takes_pointer_event(address, &press));
    runtime.update_host_lifecycle(flui_scheduler::AppLifecycleState::Detached);
    assert!(!runtime.takes_pointer_event(address, &press));
}
