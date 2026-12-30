//! A run an implicit widget lowers to a motion track (ADR-0439 §2), read through `Tester`: the raster side draws the track with no frame from the tree, a pointer event hits
//! the child where the track draws it at the event's time, and the report that the track came
//! to rest reaches the render object that stated it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Cubic, Curve, MotionOverride, MotionSpec, SharedCurve, SpringDescription, curves,
};
use flui_foundation::geometry::{Angle, Corners, EdgeInsets, Matrix4, Point, Rect, Size, Vec2};
use flui_foundation::{ChangeNotifier, Listenable, Subscription};
use flui_layer::{ColorTrack, TrackTime, TransformTrack};
use flui_objects::{
    RenderAnimatedBackdropBlur, RenderAnimatedBlur, RenderAnimatedClipRRect, RenderAnimatedOpacity,
    RenderAnimatedTransform, RenderContainer, RenderCustomPaint, Scaling, Sliding,
    TranslationFraction, Turning,
};
use flui_painting::DrawOp;
use flui_painting::paint::{ImageFilter, Paint};
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::RenderObject;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_widgets::{
    AnimatedBackdropBlur, AnimatedBlur, AnimatedClipRRect, AnimatedContainer, AnimatedOpacity,
    AnimatedRotation, AnimatedScale, AnimatedSlide, BackdropGroup, Center, ColorMotion, ColoredBox,
    CustomPaint, GestureDetector, MotionBuilder, MotionScope, Offstage, RotationPath, Semantics,
    SizedBox, Stack, TickerMode,
};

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
        .only::<Mounted<RenderAnimatedTransform<Sliding>>>()
        .expect("one slide in the frame");
    geometry.rect().expect("the slide is laid out")
}

/// The track the slide's layer carries, in logical pixels, and the tick the window shows now.
fn drawn(t: &mut Tester) -> (Option<TransformTrack>, Option<TrackTime>) {
    let mut frame = t.frame();
    let tracks = frame
        .read_all::<Mounted<RenderAnimatedTransform<Sliding>>, Option<TransformTrack>>(|slide| {
            RenderObject::<BoxProtocol>::paint_effects(slide, Size::new(SIDE, SIDE))
                .and_then(|effects| effects.track)
                .as_deref()
                .copied()
        });
    let [(_, track)] = tracks.as_slice() else {
        panic!("one slide expected, found {}", tracks.len());
    };
    (*track, frame.shown_at())
}

/// How far across `track` draws the button at `at` from where it is laid out.
fn across(track: &TransformTrack, at: TrackTime) -> f64 {
    track.matrix_at(at).transform_point(0.0, 0.0).0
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
    let offset = across(&track, shown_at);
    // More than half a side short of rest, the centre of the drawn button lies outside the box
    // it rests in: a hit there is the track's.
    assert!(
        0.2 * MOVED * SIDE < offset && offset < (MOVED - 0.5) * SIDE,
        "half way through the spring the track draws the button between start and rest, \
         {offset} from the start"
    );
    let shown = start.translate(Vec2::new(offset, 0.0)).center();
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
    let place_before = across(&before, at);
    let place_after = across(&after, at);
    assert!(
        (place_after - place_before).abs() < 1e-6,
        "the button stays where it was drawn: {place_before} then {place_after}"
    );
    let step = Duration::from_micros(100);
    let rate =
        |track| (across(track, at.saturating_add(step)) - across(track, at)) / step.as_secs_f64();
    let (arriving, departing) = (rate(&before), rate(&after));
    assert!(arriving.abs() > 1.0, "the button was moving: {arriving}");
    assert!(
        (departing - arriving).abs() <= 0.01 * arriving.abs(),
        "the button keeps its velocity: {arriving} then {departing}"
    );
}

/// A curve the raster side is not told the points of: a run eased by it stays an animation.
#[derive(Debug)]
pub(crate) struct Untold<C>(pub(crate) C);

impl<C: Curve> Curve for Untold<C> {
    fn transform(&self, t: f64) -> f64 {
        self.0.transform(t)
    }

    fn slope(&self, t: f64) -> f64 {
        self.0.slope(t)
    }
}

/// A box that scales, turns, slides, blurs and fades by `amount`, each its own way, along `curve`.
fn moved_by(amount: f64, curve: &SharedCurve, duration: Duration) -> Center {
    let slid = AnimatedSlide::new(TranslationFraction::new(amount, -0.5 * amount))
        .duration(duration)
        .curve(curve.clone())
        .child(SizedBox::new(SIDE, SIDE));
    let turned = AnimatedRotation::new(Angle::from_turns(0.3 * amount))
        .path(RotationPath::Numeric)
        .duration(duration)
        .curve(curve.clone())
        .child(slid);
    let scaled = AnimatedScale::new(1.0 + amount)
        .duration(duration)
        .curve(curve.clone())
        .child(turned);
    // At zero for the amounts below zero.
    let blurred = AnimatedBlur::new(4.0 * amount)
        .duration(duration)
        .curve(curve.clone())
        .child(scaled);
    // Between nothing and whole for every amount and overshoot the cases below take.
    Center::new().child(
        AnimatedOpacity::new(0.5 + 0.1 * amount)
            .duration(duration)
            .curve(curve.clone())
            .child(blurred),
    )
}

/// The standard deviation along x of each of `filters`, all blurs.
fn sigmas(filters: &[ImageFilter]) -> Vec<f64> {
    let sigma = |filter: &ImageFilter| match filter {
        ImageFilter::Blur { sigma_x, .. } => sigma_x.get(),
        other => panic!("only blurs are drawn: {other:?}"),
    };
    filters.iter().map(sigma).collect()
}

/// How many of the three transforms, the fade and the blur carry a track now.
fn tracks(t: &mut Tester) -> usize {
    let mut frame = t.frame();
    let fades = frame.read_all::<Mounted<RenderAnimatedOpacity>, bool>(|node| {
        node.configuration().drawn_track().is_some()
    });
    let blurs = frame.read_all::<Mounted<RenderAnimatedBlur>, bool>(|node| {
        node.configuration().drawn_track().is_some()
    });
    let glass = frame.read_all::<Mounted<RenderAnimatedBackdropBlur>, bool>(|node| {
        node.configuration().drawn_track().is_some()
    });
    let clips = frame.read_all::<Mounted<RenderAnimatedClipRRect>, bool>(|node| {
        node.configuration().drawn_track().is_some()
    });
    let slides = frame.read_all::<Mounted<RenderAnimatedTransform<Sliding>>, bool>(|node| {
        node.configuration().drawn_track().is_some()
    });
    let turns = frame.read_all::<Mounted<RenderAnimatedTransform<Turning>>, bool>(|node| {
        node.configuration().drawn_track().is_some()
    });
    frame
        .read_all::<Mounted<RenderAnimatedTransform<Scaling>>, bool>(|node| {
            node.configuration().drawn_track().is_some()
        })
        .into_iter()
        .chain(slides)
        .chain(turns)
        .chain(fades)
        .chain(blurs)
        .chain(glass)
        .chain(clips)
        .filter(|(_, tracked)| *tracked)
        .count()
}

/// Every refresh of a run, one turned back, one sent on to a third place and one whose curve or
/// duration alone changes: a curve stated as a track draws what the same curve draws as an
/// animation on the UI thread, whatever slopes it has at its ends. So it does where only the run
/// before the change or only the one after it is a track: neither the velocity, the shortening of a
/// run turned back nor the time of arrival is lost between them, but for the one frame after
/// which an idle animation starts.
///
/// Red-check: leave the arrival term out of `CubicBezierTrack::try_continuing_from`; hand the run
/// that takes a track's place no reversal or no velocity of it; or leave the time left out of
/// `Turn::length`.
/// ```diff
/// /crates/flui-layer/src/track/bezier.rs
/// -        track.arrival = (to - from.value) * curve.ease(1.0).velocity;
/// ```
/// ```diff
/// src/animated/tracked_motion.rs
/// -            reversal: self.reversal,
/// +            reversal: Reversal::from_start(value),
/// ```
/// ```diff
/// src/animated/tracked_motion.rs
/// -            velocity.as_mut()[component] = sample.velocity;
/// +            let _ = &mut velocity;
/// ```
/// ```diff
/// /crates/flui-animation/src/turn.rs
/// -            Some(remaining) => Some(remaining),
/// +            Some(_) => self.reversal.run_length(duration),
/// ```
pub(crate) fn a_curve_draws_the_same_as_a_track_and_as_an_animation() {
    // A tick of the raster side and a little: what it shows is the value of that moment.
    const REFRESH: Duration = Duration::from_micros(16_667);
    let long = Duration::from_millis(300);
    let short = Duration::from_millis(180);
    let straight = Cubic::new(0.0, 0.0, 1.0, 1.0);
    for (first, second) in [
        (curves::EASE_IN_OUT, curves::EASE_IN_OUT),
        (curves::EASE_IN, curves::EASE_OUT_BACK),
        (curves::EASE_IN_OUT_EXPO, straight),
        (straight, curves::EASE_IN_CIRC),
    ] {
        // What changes four refreshes in: the target, the curve and the duration.
        for (then, curve, duration) in [
            (1.0, first, long),
            (0.0, second, long),
            (-0.4, second, short),
            (1.0, second, long),
            (1.0, first, short),
        ] {
            let make = |curve, told| {
                if told {
                    SharedCurve::new(curve)
                } else {
                    SharedCurve::new(Untold(curve))
                }
            };
            // Whether the run before the change and the one after it are told as tracks.
            let run = |before: bool, after: bool, kept: bool| {
                let (one, other) = (make(first, before), make(curve, after));
                // The same handle again is no change of a curve compared by identity.
                let other = if kept { one.clone() } else { other };
                let mut t = Tester::mount(moved_by(0.0, &one, long));
                t.settle();
                t.replace_root(moved_by(1.0, &one, long));
                if !before {
                    t.pump(); // a track starts with the build, an animation with the next tick
                }
                let mut shown = Vec::new();
                for refresh in 0..24 {
                    if refresh == 4 {
                        t.replace_root(moved_by(then, &other, duration));
                        if before && !after {
                            t.pump();
                        }
                    }
                    t.pump_for(REFRESH);
                    let mut transforms = t.frame().transforms();
                    if transforms.is_empty() {
                        // At rest on the identity no node has a layer.
                        transforms = vec![Matrix4::IDENTITY; 3];
                    }
                    let frame = t.frame();
                    let (alphas, sigmas) = (frame.opacities(), sigmas(&frame.image_filters()));
                    shown.push((tracks(&mut t), transforms, alphas, sigmas));
                }
                shown
            };

            for (before, after) in [(true, true), (true, false), (false, true)] {
                let kept = first == curve && before == after;
                let animated = run(false, false, kept);
                let stated = run(before, after, kept);
                for (
                    refresh,
                    ((tracks, stated, faded, blurred), (none, animated, alphas, sigmas)),
                ) in stated.iter().zip(&animated).enumerate()
                {
                    let case = format!(
                        "{first:?} then {then} by {curve:?}, tracks {before} then {after}, refresh {refresh}"
                    );
                    assert_eq!(*none, 0, "{case}");
                    let expected = match refresh {
                        0..4 => Some(before),
                        // A run turned back early may rest within this refresh.
                        _ if !after || (refresh == 4 && then != 0.0) => Some(after),
                        _ => None,
                    };
                    if let Some(tracked) = expected {
                        assert_eq!(*tracks, if tracked { 5 } else { 0 }, "{case}");
                    }
                    assert_eq!(stated.len(), animated.len(), "{case}");
                    let ([faded], [alpha]) = (faded.as_slice(), alphas.as_slice()) else {
                        panic!("{case}: one opacity layer each, got {faded:?} and {alphas:?}");
                    };
                    assert!(
                        (faded - alpha).abs() < 1e-3,
                        "{case}: {faded} as a track, {alpha} as an animation"
                    );
                    let ([blurred], [sigma]) = (blurred.as_slice(), sigmas.as_slice()) else {
                        panic!("{case}: one blur each, got {blurred:?} and {sigmas:?}");
                    };
                    assert!(
                        (blurred - sigma).abs() < 5e-3,
                        "{case}: a blur of {blurred} as a track, of {sigma} as an animation"
                    );
                    for (stated, animated) in stated.iter().zip(animated) {
                        // The first twelve are of the scale and the turn, the rest pixels.
                        let near = |entry: usize| {
                            let within = if entry < 12 { 1e-3 } else { 0.05 };
                            (stated.m[entry] - animated.m[entry]).abs() < within
                        };
                        assert!(
                            (0..16).all(near),
                            "{case}: {stated:?} as a track, {animated:?} as an animation"
                        );
                    }
                }
            }
        }
    }
}

/// Reduced motion and a muted subtree are the animation's to follow: a run that
/// starts under one of them states no track.
pub(crate) fn a_run_that_does_not_move_with_the_clock_states_no_track() {
    let curve = SharedCurve::new(curves::EASE_IN_OUT);
    let run = Duration::from_millis(300);
    let muted = |amount, enabled| TickerMode::new(moved_by(amount, &curve, run)).enabled(enabled);

    let mut t = Tester::mount(muted(0.0, true));
    t.platform().set_motion(MotionOverride::Reduce);
    t.replace_root(muted(1.0, true));
    t.pump();
    assert_eq!(tracks(&mut t), 0, "reduced motion lands at once");
    t.platform().set_motion(MotionOverride::Full);
    t.replace_root(muted(0.0, true));
    t.pump();
    assert_eq!(tracks(&mut t), 5, "full motion again");
    t.settle();

    t.replace_root(muted(0.0, false));
    t.pump();
    t.replace_root(muted(1.0, false));
    t.pump_for(run * 2);
    assert_eq!(tracks(&mut t), 0, "a muted subtree draws nothing new");
    let [_, _, slid] = t
        .frame()
        .transforms()
        .try_into()
        .unwrap_or([Matrix4::IDENTITY; 3]);
    assert!(slid.is_identity(), "nor does it land: {slid:?}");
}

/// A node that is out of view when its track is reported at rest takes the track out once it is shown
/// again. The one beside it settles at the same time, so the report is made once and not for it.
///
/// Red-check: who comes back is told nothing
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/cell.rs
/// -            self.with_mut(PipelineOwner::tell_unheard_tracks);
/// ```
pub(crate) fn a_track_that_settled_out_of_view_leaves_the_scene_once_it_is_shown() {
    const RUN: Duration = Duration::from_millis(300);
    let fade = |opacity: f64| {
        AnimatedOpacity::new(opacity)
            .duration(RUN)
            .curve(curves::LINEAR)
            .child(ColoredBox::new(Color::RED).child(SizedBox::new(SIDE, SIDE)))
    };
    let view = |opacity: f64, is_hidden: bool| {
        Stack::new((
            fade(opacity),
            Offstage::new().offstage(is_hidden).child(fade(opacity)),
        ))
    };
    let mut t = Tester::mount(view(1.0, false));
    t.settle();
    t.replace_root(view(0.5, false));
    t.pump_for(RUN / 3);
    assert_eq!(tracks(&mut t), 2, "both fade");
    t.replace_root(view(0.5, true));
    t.pump_for(RUN * 2);
    assert_eq!(tracks(&mut t), 1, "the hidden one was not told");

    t.replace_root(view(0.5, false));
    t.settle();
    assert_eq!(tracks(&mut t), 0, "and is, once it is shown");
    assert_eq!(t.frame().opacities(), [0.5, 0.5]);
}

/// A fade to nothing draws its child all the way there with no frame from the tree, and the child
/// leaves the scene once the raster side reports the track at rest; a fade back in shows it again.
/// Semantics hold what the fade ends at from its start.
///
/// Red-check: let the paint rule of `RenderAnimatedOpacity` go by the resting alpha alone, leave its
/// `Track::has_settled_at` out, or let its `visits_child_for_semantics` go by the track that is
/// drawn.
/// ```diff
/// /crates/flui-objects/src/proxy/animated_opacity.rs
/// -        .skip_paint(|node| Painted::of(node.opacity.reading()) == Painted::Nothing)
/// +        .skip_paint(|node| *node.opacity.value() == 0.0)
/// ```
/// ```diff
/// /crates/flui-rendering/src/layout/tracked.rs
/// -        self.is_settled(at) && self.rest() == *value
/// +        let _ = (value, at);
/// +        false
/// ```
/// ```diff
/// /crates/flui-objects/src/proxy/animated_opacity.rs
/// -            shown.node.always_include_semantics || *shown.node.opacity.value() > 0.0
/// +            shown.node.always_include_semantics
/// +                || shown.node.opacity.reading().track.is_some()
/// +                || *shown.node.opacity.value() > 0.0
/// ```
pub(crate) fn a_fade_to_nothing_draws_its_child_until_the_track_rests() {
    const HALF: Duration = Duration::from_millis(150);
    let view = |opacity: f64| {
        AnimatedOpacity::new(opacity)
            .duration(HALF * 2)
            .curve(curves::LINEAR)
            .child(
                Semantics::new()
                    .label("Faded")
                    .child(ColoredBox::new(Color::RED).child(SizedBox::new(SIDE, SIDE))),
            )
    };
    let announced = |t: &mut Tester| t.find_all(&find::text("Faded").all()).len();
    let half_way = |t: &mut Tester| {
        t.pump_for(HALF);
        let frame = t.frame();
        let shown = frame.opacities();
        let [alpha] = shown.as_slice() else {
            panic!("one opacity layer half way, got {shown:?}");
        };
        // The window shows a tick up to two refreshes old, a tenth of the run.
        assert!((alpha - 0.5).abs() < 0.12, "half way at {alpha}");
        assert_eq!(frame.draw_list().len(), 1, "the child is drawn");
        assert_eq!(
            frame.report().pipeline.frames_produced,
            0,
            "the tree makes no frame of the fade"
        );
    };
    let mut t = Tester::mount(view(1.0));
    t.settle();
    for _ in 0..2 {
        t.replace_root(view(0.0));
        half_way(&mut t);
        assert_eq!(announced(&mut t), 0, "on its way out it is not announced");
        t.pump_for(HALF * 2);
        assert_eq!(t.frame().draw_list().len(), 0, "gone at rest");
        assert_eq!(tracks(&mut t), 0);

        t.replace_root(view(1.0));
        half_way(&mut t);
        assert_eq!(announced(&mut t), 1, "on its way in it is announced");
        t.pump_for(HALF * 2);
        let frame = t.frame();
        assert_eq!(frame.draw_list().len(), 1, "whole at rest");
        assert!(frame.opacities().is_empty(), "with no layer of its own");
    }
}

/// A blur that clears is drawn all the way there with no frame from the tree, and once the raster
/// side reports the track at rest the layer states the clear picture alone.
///
/// Red-check: answer `false` from `BlurTrack`'s `Track::has_settled_at`, or read the filter at rest in
/// `Frame::image_filters`.
/// ```diff
/// /crates/flui-rendering/src/layout/tracked.rs
/// -        self.sigma().has_settled_at(value, at)
/// +        let _ = (value, at);
/// +        false
/// ```
/// ```diff
/// /crates/flui-testing/src/frame.rs
/// -            .map_or_default(|tree| flui_rendering::testing::inspect::image_filters_at(tree, at))
/// +            .map_or_default(|tree| {
/// +                let _ = at;
/// +                flui_rendering::testing::inspect::image_filters_at(tree, TrackTime::REST)
/// +            })
/// ```
pub(crate) fn a_blur_that_clears_is_drawn_with_no_frame_of_the_tree() {
    const HALF: Duration = Duration::from_millis(150);
    let view = |sigma: f64| {
        AnimatedBlur::new(sigma)
            .duration(HALF * 2)
            .curve(curves::LINEAR)
            .child(ColoredBox::new(Color::RED).child(SizedBox::new(SIDE, SIDE)))
    };
    let mut t = Tester::mount(view(8.0));
    t.settle();
    t.replace_root(view(0.0));
    t.pump_for(HALF);
    let frame = t.frame();
    let shown = sigmas(&frame.image_filters());
    // The window shows a tick up to two refreshes old, a tenth of the run.
    assert!(
        matches!(shown[..], [sigma] if (sigma - 4.0).abs() < 1.0),
        "half way at {shown:?}"
    );
    assert_eq!(frame.report().pipeline.frames_produced, 0);

    t.pump_for(HALF * 2);
    assert_eq!(sigmas(&t.frame().image_filters()), [0.0]);
    assert_eq!(tracks(&mut t), 0, "the settle report took the track off");
}

/// Glass that clears, and frosts again, is drawn all the way with no frame from the tree; once the
/// raster side reports it clear, no backdrop is read, except by a pane of a group, which may read
/// for the others.
///
/// Red-check: answer `false` from `BlurTrack`'s `Track::has_settled_at`, the backdrop out of
/// `Layer::track_settles_at`, or the group out of what `AnimatedBackdropBlur` builds.
/// ```diff
/// /crates/flui-rendering/src/layout/tracked.rs
/// -        self.sigma().has_settled_at(value, at)
/// +        let _ = (value, at);
/// +        false
/// ```
/// ```diff
/// /crates/flui-layer/src/layer.rs
/// -            Layer::BackdropFilter(layer) => layer.settles_at(),
/// +            Layer::BackdropFilter(_) => None,
/// ```
/// ```diff
/// src/animated/animated_backdrop_blur.rs
/// -group: view.grouped.then(|| BackdropGroup::maybe_of(ctx)).flatten(),
/// +group: None,
/// ```
pub(crate) fn glass_that_clears_is_drawn_with_no_frame_of_the_tree() {
    const HALF: Duration = Duration::from_millis(150);
    let view = |sigma: f64, grouped: bool| {
        let glass = AnimatedBackdropBlur::new(sigma)
            .duration(HALF * 2)
            .curve(curves::LINEAR);
        let glass = if grouped { glass.grouped() } else { glass };
        BackdropGroup::new(Stack::new((
            ColoredBox::new(Color::RED).child(SizedBox::new(SIDE, SIDE)),
            glass.child(SizedBox::new(SIDE, SIDE)),
        )))
    };
    for (grouped, goal, rest) in [
        (false, 0.0, vec![]),
        (false, 8.0, vec![8.0]),
        (true, 0.0, vec![0.0]),
        (true, 8.0, vec![8.0]),
    ] {
        let mut t = Tester::mount(view(8.0 - goal, grouped));
        t.settle();
        t.replace_root(view(goal, grouped));
        t.pump_for(HALF);
        let frame = t.frame();
        let shown = sigmas(&frame.backdrop_filters());
        // The window shows a tick up to two refreshes old, a tenth of the run.
        assert!(
            matches!(shown[..], [sigma] if (sigma - 4.0).abs() < 1.0),
            "half way to {goal} at {shown:?}"
        );
        assert_eq!(frame.report().pipeline.frames_produced, 0);
        t.pump_for(HALF * 2);
        assert_eq!(
            sigmas(&t.frame().backdrop_filters()),
            rest,
            "at rest at {goal}, grouped: {grouped}"
        );
        assert_eq!(tracks(&mut t), 0, "the settle report took the track off");
    }
}

/// A row that opens into a card, its lower side and its corners, is drawn all the way with no frame
/// from the tree, and once the raster side reports it at rest the layer states the shape alone.
///
/// Red-check: answer `false` from `Track::has_settled_at` of the clip's motion, or leave the rounded clips out of
/// `Layer::track_settles_at`.
/// ```diff
/// /crates/flui-objects/src/proxy/inset_clip.rs
/// -        self.settles_at() <= at && *value == InsetClip { insets, radii }
/// +        let _ = (value, at, insets, radii);
/// +        false
/// ```
/// ```diff
/// /crates/flui-layer/src/layer.rs
/// -            Layer::ClipRRect(layer) if layer.is_clipping() => {
/// -                layer.track().map(ClipTrack::settles_at)
/// -            }
/// ```
pub(crate) fn a_clip_opens_with_no_frame_of_the_tree() {
    const HALF: Duration = Duration::from_millis(150);
    let view = |radius: f64, hidden: f64| {
        Center::new().child(
            AnimatedClipRRect::new(0.0)
                .radii(Corners::top(radius))
                .inset(EdgeInsets::new(0.0, 0.0, hidden, 0.0))
                .duration(HALF * 2)
                .curve(curves::LINEAR)
                .child(ColoredBox::new(Color::RED).child(SizedBox::new(SIDE, SIDE))),
        )
    };
    // The radius of an upper corner and of a lower one, and what is shown of the height.
    let shown = |t: &mut Tester| {
        let clips = t.frame().clip_rrects();
        let [clip] = clips[..] else {
            panic!("one clip: {clips:?}");
        };
        [clip.top_left.x, clip.bottom_left.x, clip.height()]
    };
    let mut t = Tester::mount(view(40.0, SIDE - 40.0));
    t.settle();
    assert_eq!(shown(&mut t), [40.0, 0.0, 40.0]);
    t.replace_root(view(0.0, 0.0));
    t.pump_for(HALF);
    let [upper, lower, height] = shown(&mut t);
    // The window shows a tick up to two refreshes old, a tenth of the run.
    let half_way = 40.0 + (SIDE - 40.0) / 2.0;
    assert!((upper - 20.0).abs() < 5.0, "half way at {upper}");
    assert!(
        (height - half_way).abs() < SIDE / 10.0,
        "half way at {height}"
    );
    assert_eq!(lower, 0.0);
    assert_eq!(t.frame().report().pipeline.frames_produced, 0);

    t.pump_for(HALF * 2);
    assert_eq!(shown(&mut t), [0.0, 0.0, SIDE]);
    assert_eq!(tracks(&mut t), 0, "the settle report took the track off");
}

/// The background of a container goes to its new colour with no frame from the tree, starts from
/// the one shown where it is turned back midway, and is an ordinary fill once it rests. A curve the
/// raster side is not told rebuilds the container as it runs, and a colour that appears stands at once.
///
/// Red-check: leave the track out of the `Container` the state builds, and the colour jumps; leave
/// out the relay of `MovingColor`, and the curve that is not told stands still.
/// ```diff
/// src/animated/animated_container.rs
/// -            color: (self.color.as_ref()).and_then(|color| color.motion.track()),
/// +            color: None,
/// ```
/// ```diff
/// src/animated/animated_container.rs
/// -        let relay = relay_to(notifications, &motion.stream());
/// +        let _ = notifications;
/// +        let relay = relay_to(&Rc::new(ChangeNotifier::new()), &motion.stream());
/// ```
pub(crate) fn a_container_changes_its_colour_with_no_frame_of_the_tree() {
    const HALF: Duration = Duration::from_millis(150);
    let view = |color: Option<Color>, told: bool| {
        let container = AnimatedContainer::new()
            .child(SizedBox::new(SIDE, SIDE))
            .duration(HALF * 2);
        let container = match color {
            Some(color) => container.color(color),
            None => container,
        };
        Center::new().child(if told {
            container.curve(curves::LINEAR)
        } else {
            container.curve(Untold(curves::LINEAR))
        })
    };
    // The lightness of the background now, and whether a track draws it.
    let shown = |t: &mut Tester| {
        let mut frame = t.frame();
        let at = frame.shown_at();
        let grounds = frame
            .read_all::<Mounted<RenderContainer>, (Option<Color>, Option<ColorTrack>)>(|node| {
                let node = node.configuration();
                (node.color(), node.drawn_color_track().cloned())
            });
        let [(_, (color, track))] = &grounds[..] else {
            panic!("one container: {grounds:?}");
        };
        let color = match (track, at) {
            (Some(track), Some(at)) => Some(track.color_at(at)),
            _ => *color,
        };
        let light = color.map(|color| f64::from(color.to_premultiplied_oklab().l));
        (light, track.is_some())
    };
    let light = |t: &mut Tester| shown(t).0.expect("a background");

    let mut t = Tester::mount(view(None, true));
    t.settle();
    assert_eq!(shown(&mut t), (None, false));
    t.replace_root(view(Some(Color::BLACK), true));
    assert_eq!(shown(&mut t), (Some(0.0), false), "it appears at once");

    t.replace_root(view(Some(Color::WHITE), true));
    t.pump_for(HALF);
    // The window shows a tick up to two refreshes old, a tenth of the run.
    let half_way = light(&mut t);
    assert!((half_way - 0.5).abs() < 0.12, "half way at {half_way}");
    assert_eq!(t.frame().report().pipeline.frames_produced, 0);
    t.replace_root(view(Some(Color::BLACK), true));
    let turned = light(&mut t);
    assert!((turned - half_way).abs() < 0.12, "{half_way} to {turned}");
    t.pump_for(HALF * 2);
    assert_eq!(shown(&mut t), (Some(0.0), false), "the track came off");

    t.replace_root(view(Some(Color::WHITE), false));
    t.pump_for(HALF);
    let (half_way, tracked) = shown(&mut t);
    assert!((half_way.expect("a background") - 0.5).abs() < 0.12);
    assert!(!tracked, "a curve the raster side has no form of");
    t.settle();
    assert!((light(&mut t) - 1.0).abs() < 1e-3);
    t.replace_root(view(None, true));
    assert_eq!(shown(&mut t), (None, false));
}

/// A square a [`ColorMotion`] moves the colour of, black or white, with no view rebuilt for it.
#[derive(Clone, StatefulView)]
struct Lamp {
    /// Set by the state, for the test to retarget through.
    switch: Rc<RefCell<Option<Rc<LampMotion>>>>,
}

/// What the state of a [`Lamp`] shares with its painter.
#[derive(Debug)]
struct LampMotion {
    color: RefCell<ColorMotion>,
    repaint: Rc<ChangeNotifier>,
    _relay: Subscription,
    paints: Cell<u32>,
    /// How often the painter was told that the run rests, and whether it keeps the run all the same.
    told: Cell<u32>,
    keeps: Cell<bool>,
}

impl LampMotion {
    fn go(&self, color: Color, curve: SharedCurve, duration: Duration) {
        let motion = MotionSpec::default().duration(duration).curve(curve);
        assert!(self.color.borrow_mut().retarget(color, &motion));
        self.repaint.notify_listeners();
    }
}

/// How far to the right a [`LampPainter`] leaves its canvas before it draws the square.
const SHIFT: f64 = 7.0;

#[derive(Debug)]
struct LampPainter(Rc<LampMotion>);

impl CustomPainter for LampPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        self.0.paints.set(self.0.paints.get() + 1);
        let whole = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().translate(SHIFT, 0.0);
        self.0.color.borrow().draw(ctx, |canvas, color| {
            canvas.draw_rect(whole, &Paint::fill(color));
        });
        if self.0.color.borrow().value().is_transparent() {
            ctx.canvas().draw_rect(whole, &Paint::fill(Color::RED));
        }
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.0.repaint) as Rc<dyn Listenable>)
    }

    fn motion_settled(&self, at: TrackTime) {
        self.0.told.set(self.0.told.get() + 1);
        if !self.0.keeps.get() {
            self.0.color.borrow_mut().settle(at);
        }
    }
}

struct LampState(Rc<LampMotion>);

impl StatefulView for Lamp {
    type State = LampState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> LampState {
        let color = ColorMotion::new("Lamp", Color::BLACK, &MotionScope::default());
        let repaint = Rc::new(ChangeNotifier::new());
        let tells = Rc::clone(&repaint);
        let relay = color.listen(Rc::new(move || tells.notify_listeners()));
        let motion = Rc::new(LampMotion {
            color: RefCell::new(color),
            repaint,
            _relay: relay,
            paints: Cell::new(0),
            told: Cell::new(0),
            keeps: Cell::new(false),
        });
        self.switch.replace(Some(Rc::clone(&motion)));
        LampState(motion)
    }
}

impl ViewState<Lamp> for LampState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.0.color.borrow_mut().follow(&MotionScope::of(ctx));
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.0.color.borrow_mut().follow(&MotionScope::of(ctx));
    }

    fn build(&self, _view: &Lamp, _ctx: &dyn BuildContext) -> impl IntoView {
        CustomPaint::new()
            .size(Size::new(SIDE, SIDE))
            .painter(LampPainter(Rc::clone(&self.0)))
    }

    fn dispose(&mut self) {
        self.0.color.borrow_mut().dispose();
    }
}

/// A painter that keeps its run past the report is told once, however often it paints after it: were it
/// told at each paint, which the report itself asks for, the frames would never end.
///
/// Red-check: a node in view all along is told again
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/paint/settled_tracks.rs
/// -            if rests && !was_shown() {
/// +            if rests {
/// ```
pub(crate) fn a_painter_that_keeps_its_settled_run_is_told_once() {
    const RUN: Duration = Duration::from_millis(150);
    let switch = Rc::default();
    let mut t = Tester::mount(Center::new().child(Lamp {
        switch: Rc::clone(&switch),
    }));
    t.settle();
    let lamp = switch.borrow().clone().expect("a mounted lamp");
    lamp.keeps.set(true);
    lamp.go(Color::WHITE, SharedCurve::new(curves::LINEAR), RUN);
    t.pump_for(RUN * 3);
    assert_eq!(lamp.told.get(), 1);
    lamp.repaint.notify_listeners();
    t.pump_for(RUN);
    assert_eq!(lamp.told.get(), 1, "a paint of its own tells it nothing");
}

/// A painter's colour goes to each target with no frame from the tree between, from the colour
/// shown where it is turned back, and is plain ink at rest; the painter lets the run go there. A
/// curve the raster side is not told calls the painter at each frame. The ink stands at the origin
/// of the box all along, whatever transform the painter left.
///
/// Red-check: follow without the clock of the runtime, and no track is stated.
/// ```diff
/// src/animated/color_motion.rs
/// -        self.motion.set_clock(scope.clock.clone());
/// ```
/// Red-check: let go of any run, and the one stated after the report's ends.
/// ```diff
/// src/animated/tracked_motion.rs
/// -        if (self.run.as_ref()).is_some_and(|run| run.settles_at() <= at) {
/// +        if self.run.is_some() {
/// ```
pub(crate) fn a_painters_colour_moves_with_no_frame_of_the_tree() {
    const HALF: Duration = Duration::from_millis(150);
    let switch = Rc::default();
    let mut t = Tester::mount(Center::new().child(Lamp {
        switch: Rc::clone(&switch),
    }));
    t.settle();
    let lamp = switch.borrow().clone().expect("a mounted lamp");
    let light = |color: Color| f64::from(color.to_premultiplied_oklab().l);
    let left = (t.frame().only::<Mounted<RenderCustomPaint>>())
        .expect("one square")
        .to_window
        .expect("a placed square")
        .translation_component()
        .0;
    // The lightness shown now, and whether a track draws it.
    let shown = |t: &mut Tester| {
        let tints = t.frame().tints();
        let drawn = t.frame().draw_list();
        for command in &drawn {
            if matches!(command.op, DrawOp::Rect { .. }) {
                assert_eq!(command.transform.translation_component().0, left);
            }
        }
        let fills = drawn.colors();
        match (&tints[..], &fills[..]) {
            ([tint], [Color::WHITE]) => (light(*tint), true),
            ([], [fill]) => (light(*fill), false),
            other => panic!("one fill: {other:?}"),
        }
    };
    let linear = || SharedCurve::new(curves::LINEAR);
    assert_eq!(shown(&mut t), (0.0, false));

    lamp.go(Color::WHITE, linear(), HALF * 2);
    lamp.paints.set(0);
    t.pump_for(HALF);
    let (half_way, tracked) = shown(&mut t);
    // The window shows a tick up to two refreshes old, a tenth of the run.
    assert!(tracked && (half_way - 0.5).abs() < 0.12, "{half_way}");
    let stated = lamp.paints.get();
    t.pump_for(HALF / 2);
    assert_eq!(lamp.paints.get(), stated, "no paint on the way");
    assert_eq!(t.frame().report().pipeline.frames_produced, 0);

    let (before, _) = shown(&mut t);
    lamp.go(Color::BLACK, linear(), HALF * 2);
    // The report of a run that rested earlier is none of this one's.
    lamp.color.borrow_mut().settle(TrackTime::ZERO);
    t.pump();
    let (turned, tracked) = shown(&mut t);
    assert!(
        tracked && (turned - before).abs() < 0.12,
        "{before} to {turned}"
    );
    t.pump_for(HALF * 3);
    assert_eq!(shown(&mut t), (0.0, false), "the track came off");
    assert!(lamp.color.borrow_mut().settle(TrackTime::ZERO), "let go");

    lamp.go(
        Color::WHITE,
        SharedCurve::new(Untold(curves::LINEAR)),
        HALF * 2,
    );
    lamp.paints.set(0);
    t.pump_for(HALF);
    let (half_way, tracked) = shown(&mut t);
    assert!(!tracked && (half_way - 0.5).abs() < 0.12, "{half_way}");
    assert!(lamp.paints.get() > 2, "each frame of it");
    t.settle();
    assert!((shown(&mut t).0 - 1.0).abs() < 1e-3);

    // Ink that rests transparent ends the painter's transform as any other: the square drawn after
    // it stands where the ink would.
    lamp.go(
        Color::TRANSPARENT,
        SharedCurve::new(Untold(curves::LINEAR)),
        HALF,
    );
    t.settle();
    assert_eq!(shown(&mut t), (light(Color::RED), false));
}
