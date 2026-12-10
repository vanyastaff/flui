//! A spring an implicit widget lowers to a motion track (ADR-0439 §2), read through
//! `Tester`: the raster side draws the track with no frame from the tree, a pointer event hits
//! the child where the track draws it at the event's time, and the report that the track came
//! to rest reaches the render object that stated it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::SpringDescription;
use flui_foundation::geometry::{Rect, Vec2};
use flui_layer::{TrackTime, TransformTrack};
use flui_objects::{RenderAnimatedTransform, TranslationFraction};
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_widgets::{AnimatedSlide, Center, ColoredBox, GestureDetector, MotionBuilder, SizedBox};

/// The button's side, in logical pixels.
const SIDE: f64 = 100.0;
/// The slide's target, in fractions of the button: two of its widths to the right.
const MOVED: f64 = 2.0;
/// When the first tap lands after the move starts, about half way through the spring.
const MID_FLIGHT: Duration = Duration::from_millis(200);

/// A critically damped spring that covers about half the move in [`MID_FLIGHT`].
fn spring() -> SpringDescription {
    SpringDescription::with_damping_ratio(1.0, 64.0, 1.0).expect("a critically damped spring")
}

/// A centred button that slides by `dx` of its width with [`spring`], counting its taps.
fn slid(dx: f64, taps: &Rc<Cell<u32>>) -> Center {
    let taps = Rc::clone(taps);
    Center::new().child(
        AnimatedSlide::new(TranslationFraction::new(dx, 0.0))
            .spring(spring())
            .child(
                GestureDetector::new()
                    .on_tap(move |_| taps.set(taps.get() + 1))
                    .child(ColoredBox::new(Color::rgb(0, 0, 255)).child(SizedBox::new(SIDE, SIDE))),
            ),
    )
}

/// The slide's own box, where layout placed it before any translation.
fn laid_out(t: &mut Tester) -> Rect {
    let geometry: RenderGeometry = t
        .frame()
        .only::<RenderAnimatedTransform>()
        .expect("one slide in the frame");
    geometry.rect().expect("the slide is laid out")
}

/// The track the slide's layer carries, in logical pixels, and the tick the window shows now.
fn drawn(t: &mut Tester) -> (Option<TransformTrack>, Option<TrackTime>) {
    let mut frame = t.frame();
    let tracks = frame.read_all::<RenderAnimatedTransform, Option<TransformTrack>>(|slide| {
        slide.drawn_track().copied()
    });
    let [(_, track)] = tracks.as_slice() else {
        panic!("one slide expected, found {}", tracks.len());
    };
    (*track, frame.shown_at())
}

fn tap(t: &mut Tester, x: f64, y: f64) {
    t.perform(&tap_at(LogicalPoint::new(x, y)));
}

/// A tap half way through the spring hits the button where the track draws it at the tap's
/// tick, outside the box layout, coordinates and semantics already place it in; a tap inside
/// that resting box misses, as does one inside the box it started from.
pub(crate) fn a_tap_mid_flight_hits_the_button_where_its_track_draws_it() {
    let taps = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(slid(0.0, &taps));
    t.settle();
    let start = laid_out(&mut t);
    let rest = start.translate(Vec2::new(MOVED * SIDE, 0.0));

    t.replace_root(slid(MOVED, &taps));
    t.pump_for(MID_FLIGHT);
    let (track, shown_at) = drawn(&mut t);
    let track = track.expect("the spring is drawn as a track");
    let shown_at = shown_at.expect("the frame stated a cadence");
    let offset = track.offset_at(shown_at);
    // More than half a side short of rest, the centre of the drawn button lies outside the box
    // it rests in: a hit there is the track's.
    assert!(
        -0.8 * MOVED * SIDE < offset.dx && offset.dx < -0.5 * SIDE,
        "half way through the spring the track draws the button between start and rest, \
         {offset:?} short of rest"
    );
    let shown = rest.translate(Vec2::new(offset.dx, offset.dy)).center();
    tap(&mut t, shown.x, shown.y);
    assert_eq!(taps.get(), 1, "the button is hit where the track draws it");

    // Each tap plays over a few ticks, so the button moves on between them: a tap just inside
    // the far edge of each box misses while the button is more than that short of it.
    let y = rest.center().y;
    tap(&mut t, rest.max.x - 5.0, y);
    tap(&mut t, start.min.x + 5.0, y);
    assert_eq!(
        taps.get(),
        1,
        "nothing is drawn where the button rests or where it started"
    );
}

/// The raster side's report that the track came to rest reaches the render object that stated
/// it: the layer drops the track, and the button is hit at its resting place.
pub(crate) fn the_settle_report_reaches_the_render_object_that_stated_the_track() {
    let taps = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(slid(0.0, &taps));
    t.settle();
    let start = laid_out(&mut t);
    let rest = start.translate(Vec2::new(MOVED * SIDE, 0.0));

    t.replace_root(slid(MOVED, &taps));
    t.pump_for(MID_FLIGHT);
    let (track, _) = drawn(&mut t);
    let settles_at = track.expect("the spring is drawn as a track").settles_at();

    t.pump_for(Duration::from_secs(3));
    let (track, shown_at) = drawn(&mut t);
    assert!(
        shown_at.is_some_and(|at| at >= settles_at),
        "the window shows a tick past the track's rest"
    );
    assert_eq!(track, None, "the settled track left the layer");

    tap(&mut t, start.center().x, start.center().y);
    assert_eq!(taps.get(), 0, "nothing is drawn at the start");
    tap(&mut t, rest.center().x, rest.center().y);
    assert_eq!(taps.get(), 1, "the button is hit at rest");
}

/// A new offset given mid-flight restates the track from the place and velocity the old one
/// draws at that instant: the button neither jumps nor changes speed.
pub(crate) fn a_retarget_mid_flight_keeps_the_drawn_place_and_velocity() {
    let taps = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(slid(0.0, &taps));
    t.settle();
    t.replace_root(slid(MOVED, &taps));
    t.pump_for(MID_FLIGHT);
    let (before, _) = drawn(&mut t);
    let before = before.expect("the first spring is drawn as a track");

    let replacement = 1.0;
    t.replace_root(slid(replacement, &taps));
    let (after, at) = drawn(&mut t);
    let after = after.expect("the second spring is drawn as a track");
    let at = at.expect("the frame stated a cadence");
    let place_before = MOVED * SIDE + before.offset_at(at).dx;
    let place_after = replacement * SIDE + after.offset_at(at).dx;
    assert!(
        (place_after - place_before).abs() < 1e-6,
        "the button stays where it was drawn: {place_before} then {place_after}"
    );
    let arriving = before.velocity_at(at).dx;
    let departing = after.velocity_at(at).dx;
    assert!(arriving.abs() > 1.0, "the button was moving: {arriving}");
    assert!(
        (departing - arriving).abs() <= 0.01 * arriving.abs(),
        "the button keeps its velocity: {arriving} then {departing}"
    );
}
