//! `InkWell`'s state layer and ripple, read from the recorded display list on
//! virtual time: the M3 state-layer alpha, the wave's radius and fade timing,
//! clipping to the well, reduced motion and a disabled configuration.
//!
//! Input goes through the window's input path. A touch contact's press and release each land at
//! the instant they are played, with a frame at that instant, so the timings below count from
//! them; a move lasts one input step ([`STEP`]) before its frame, and the waits after a move
//! count that step in. Each well holds a label, as an application's well shows content a reader
//! can speak.

use std::time::Duration;

use flui_material::{InkWell, RippleConfiguration, RippleScope, StateLayerAlpha, Theme, ThemeData};
use flui_objects::RenderInteractive;
use flui_protocol::client::Connection as _;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{PointerButton, PointerDevice, STEP};
use flui_rendering::layout::Mounted;
use flui_sdk::animation::MotionOverride;
use flui_sdk::geometry::{Point, Rect};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{Alignment, DrawOp, TrackTime};
use flui_sdk::platform::{MotionPreference, SystemPreferences};
use flui_sdk::view::environment::AnimationRegistryScope;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Align, ColoredBox, GestureDetector, OverflowBox, Row, SizedBox, Text, WidgetState,
    WidgetStateProperty, WidgetStatesController,
};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};

const WIDTH: f64 = 100.0;
const HEIGHT: f64 = 40.0;
/// The tint every row configures; its alpha is 1.
const TINT: Color = Color::RED;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// A `WIDTH` by `HEIGHT` box labelled "Ink".
fn labelled() -> SizedBox {
    SizedBox::new(WIDTH, HEIGHT).child(Text::new("Ink"))
}

fn well() -> InkWell {
    InkWell::new().child(labelled()).on_tap(|_| {})
}

fn tinted(child: impl IntoView) -> RippleScope {
    RippleScope::new(
        Some(RippleConfiguration {
            color: Some(TINT),
            alpha: StateLayerAlpha::M3,
        }),
        child,
    )
}

/// `view` in a window of `width` by `HEIGHT`, a frame on.
fn mount_wide(view: impl IntoView, width: u32) -> Tester {
    let mut t = Tester::mount_in(view, TestWindow::new(WindowSpec::new(width, HEIGHT as u32)));
    t.pump_for(ms(16));
    t
}

fn mount(view: impl IntoView) -> Tester {
    mount_wide(view, WIDTH as u32)
}

/// The touch contact of the tests.
fn finger() -> HeldPointer {
    HeldPointer::touch()
}

/// The contact goes down at `(x, y)`, after the step that brings it there.
fn down(t: &mut Tester, x: f64, y: f64) {
    finger().press(t, LogicalPoint::new(x, y));
}

/// The contact lifts where it is.
fn lift(t: &mut Tester) {
    finger().release(t);
}

/// The held contact moves to `(x, y)` at once; the act lasts one [`STEP`].
fn drag_to(t: &mut Tester, x: f64, y: f64) {
    finger().move_to(t, LogicalPoint::new(x, y));
}

/// A mouse with no button down moves to `(x, y)`; the act lasts one [`STEP`].
fn hover(t: &mut Tester, x: f64, y: f64) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)))
            .build(),
    );
}

/// One painted piece of ink, in root space, with the clip it was drawn under.
#[derive(Debug)]
enum Ink {
    Layer {
        alpha: f64,
        visible: Option<Rect>,
    },
    Wave {
        center: Point,
        radius: f64,
        alpha: f64,
        visible: Option<Rect>,
    },
}

/// Every rect and circle shown in the tint now, with the part its clip lets
/// through: the clip stack follows `Save`/`Restore` and each clip's bounds,
/// inside the clip, the opacity and the tint of the layers above the command.
fn ink(t: &mut Tester) -> Vec<Ink> {
    let mut clips: Vec<Option<Rect>> = vec![None];
    let mut painted = Vec::new();
    let clip_to = |current: Option<Rect>, bounds: Rect| match current {
        Some(clip) => Some(
            clip.intersect(&bounds)
                .unwrap_or(Rect::from_ltwh(0.0, 0.0, 0.0, 0.0)),
        ),
        None => Some(bounds),
    };
    for shown in t.frame().shown_commands() {
        let command = &shown.command;
        let current = *clips
            .last()
            .expect("BUG: the root clip level is never popped");
        let inside = match shown.clip {
            Some(layers) => clip_to(current, layers),
            None => current,
        };
        let to_root = |rect: Rect| command.transform.transform_rect(&rect);
        let tinted = |color: Color| color.with_opacity(1.0) == TINT;
        match &command.op {
            DrawOp::Save | DrawOp::SaveLayer { .. } => clips.push(current),
            DrawOp::Restore | DrawOp::RestoreLayer => {
                if clips.len() > 1 {
                    clips.pop();
                }
            }
            DrawOp::ClipRect { rect, .. } => {
                *clips.last_mut().expect("BUG: a clip level exists") =
                    clip_to(current, to_root(*rect));
            }
            DrawOp::ClipRRect { rrect, .. } => {
                let rrect = command.payload(*rrect);
                let bounds = Rect::from_ltwh(
                    rrect.left(),
                    rrect.top(),
                    rrect.right() - rrect.left(),
                    rrect.bottom() - rrect.top(),
                );
                *clips.last_mut().expect("BUG: a clip level exists") =
                    clip_to(current, to_root(bounds));
            }
            DrawOp::RRect { rrect, paint }
                if tinted(paint.color) || paint.color == Color::WHITE =>
            {
                let color = if paint.color == Color::WHITE {
                    let color = shown.tint.expect("white ink stands in a tint");
                    assert!(
                        color.is_transparent() || color.red_f32() > 0.99,
                        "{color:?}"
                    );
                    color
                } else {
                    paint.color
                };
                let rrect = command.payload(*rrect);
                let bounds =
                    Rect::from_ltwh(rrect.left(), rrect.top(), rrect.width(), rrect.height());
                painted.push(Ink::Layer {
                    alpha: f64::from(color.opacity()) * shown.opacity,
                    visible: clip_to(inside, to_root(bounds)),
                });
            }
            DrawOp::Circle {
                center,
                radius,
                paint,
            } if tinted(paint.color) && shown.opacity > 0.0 => {
                let (x, y) = command.transform.transform_point(center.x, center.y);
                let bounds = to_root(Rect::from_ltwh(
                    center.x - radius,
                    center.y - radius,
                    radius * 2.0,
                    radius * 2.0,
                ));
                painted.push(Ink::Wave {
                    center: Point::new(x, y),
                    radius: bounds.width() / 2.0,
                    alpha: f64::from(paint.color.opacity()) * shown.opacity,
                    visible: clip_to(inside, bounds),
                });
            }
            _ => {}
        }
    }
    painted
}

fn waves(t: &mut Tester) -> Vec<(Point, f64, f64)> {
    ink(t)
        .into_iter()
        .filter_map(|ink| match ink {
            Ink::Wave {
                center,
                radius,
                alpha,
                ..
            } => Some((center, radius, alpha)),
            Ink::Layer { .. } => None,
        })
        .collect()
}

fn layers(t: &mut Tester) -> Vec<f64> {
    ink(t)
        .into_iter()
        .filter_map(|ink| match ink {
            Ink::Layer { alpha, .. } => Some(alpha),
            Ink::Wave { .. } => None,
        })
        .collect()
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 2e-3,
        "{what}: expected {expected}, painted {actual}"
    );
}

/// The clock's reading. An act that brings the pointer to a place lands a [`STEP`] after it, a
/// release or a cancel at once.
fn now(t: &Tester) -> TrackTime {
    TrackTime::since_epoch(t.connection().now().time)
}

/// The part of a wave's 75 ms fade-in passed at `at`.
fn faded_in(pressed: TrackTime, at: TrackTime) -> f64 {
    (at.saturating_duration_since(pressed).as_secs_f64() / 0.075).min(1.0)
}

/// What the 150 ms fade-out begun at `begun` leaves in the frame shown now, which is of the
/// display's last tick, up to a refresh before the clock.
fn faded_out(t: &mut Tester, begun: TrackTime) -> f64 {
    let shown = t.frame().shown_at().expect("a presented scene");
    let left = 1.0 - shown.saturating_duration_since(begun).as_secs_f64() / 0.15;
    assert!(0.3 < left && left < 0.7, "about halfway: {left}");
    left
}

/// A settled hover paints the shape at the hover token times the tint's
/// alpha, and no wave.
#[test]
fn a_settled_hover_paints_the_hover_state_layer() {
    let mut t = mount(tinted(well()));
    hover(&mut t, 50.0, 20.0);
    t.pump_for(ms(16));
    let layers = layers(&mut t);
    assert_eq!(layers.len(), 1, "one state layer: {:?}", ink(&mut t));
    assert_close(layers[0], 0.08, "hover state-layer alpha");
    assert!(waves(&mut t).is_empty(), "hover grows no wave");
    t.finish();
}

/// 100 ms into a press, the wave is centred on the contact with a radius
/// strictly between `0.3 × max(w, h)` and the farthest corner plus 10.
#[test]
fn a_held_press_grows_a_wave_between_its_start_and_end_radius() {
    let mut t = mount(tinted(well()));
    down(&mut t, 10.0, 10.0);
    t.pump_for(ms(50));
    t.pump_for(ms(50));
    let waves = waves(&mut t);
    assert_eq!(waves.len(), 1, "one wave: {:?}", ink(&mut t));
    let (center, radius, _) = waves[0];
    assert_close(center.x, 10.0, "wave origin x");
    assert_close(center.y, 10.0, "wave origin y");
    let start = 0.3 * WIDTH;
    let end = (WIDTH - 10.0).hypot(HEIGHT - 10.0) + 10.0;
    assert!(
        start + 1.0 < radius && radius < end - 1.0,
        "radius {radius} must lie strictly between {start} and {end}"
    );
    lift(&mut t);
    t.finish();
}

/// A release 30 ms into the press waits for the 75 ms fade-in: at 75 ms the
/// wave is at the full pressed alpha, then it fades out over 150 ms.
#[test]
fn a_quick_release_finishes_the_fade_in_before_fading_out() {
    let mut t = mount(tinted(well()));
    let pressed = now(&t).saturating_add(STEP);
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(30));
    lift(&mut t);
    // The contact has come down and lifted a frame each since.
    t.pump_for(ms(45).saturating_sub(2 * STEP));
    let shown = t.frame().shown_at().expect("a presented scene");
    let passed = faded_in(pressed, shown);
    assert!(passed > 0.75, "about complete: {passed}");
    let at_fade_in = waves(&mut t);
    assert_eq!(at_fade_in.len(), 1, "the wave is visible at 75 ms");
    assert_close(
        at_fade_in[0].2,
        0.10 * passed,
        "wave alpha when its fade-in completes",
    );
    assert!(
        layers(&mut t).iter().all(|alpha| *alpha == 0.0),
        "while the wave runs it carries the press, not the state layer: {:?}",
        ink(&mut t)
    );
    t.pump_for(ms(75));
    let halfway = waves(&mut t);
    assert_eq!(halfway.len(), 1, "the wave is fading at 150 ms");
    assert_close(
        halfway[0].2,
        0.10 * faded_out(&mut t, pressed.saturating_add(ms(75))),
        "wave alpha halfway through its fade-out",
    );
    t.pump_for(ms(100));
    assert!(
        waves(&mut t).is_empty(),
        "the wave is gone after its fade-out"
    );
    t.finish();
}

/// A cancelled contact fades out at once, from where its fade-in had got to.
#[test]
fn a_cancelled_press_fades_out_at_once() {
    let mut t = mount(tinted(well()));
    let pressed = now(&t).saturating_add(STEP);
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(30));
    assert_eq!(waves(&mut t).len(), 1, "the wave is fading in at 30 ms");
    let cancelled = now(&t);
    let reached = faded_in(pressed, cancelled);
    assert!(reached < 0.9, "part of the way in: {reached}");
    finger().cancel(&mut t);
    t.pump_for(ms(75));
    let fading = waves(&mut t);
    assert_eq!(
        fading.len(),
        1,
        "the wave is fading out 75 ms after the cancel"
    );
    assert_close(
        fading[0].2,
        0.10 * reached * faded_out(&mut t, cancelled),
        "wave alpha halfway through its fade-out",
    );
    t.finish();
}

/// Reduced motion paints the pressed state layer and no expanding circle,
/// both while the contact is held and after the tap.
#[test]
fn reduced_motion_paints_the_state_layer_without_a_wave() {
    let mut t = mount(tinted(well()));
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump_for(ms(16));
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(16));
    assert!(waves(&mut t).is_empty(), "no wave under a held press");
    let held = layers(&mut t);
    assert_eq!(
        held.len(),
        1,
        "a held press shows the state layer: {:?}",
        ink(&mut t)
    );
    assert_close(held[0], 0.10, "held pressed state-layer alpha");
    lift(&mut t);
    t.pump_for(ms(16));
    assert!(waves(&mut t).is_empty(), "no wave after the tap");
    let layers = layers(&mut t);
    assert_eq!(layers.len(), 1, "one state layer: {:?}", ink(&mut t));
    assert_close(layers[0], 0.10, "pressed state-layer alpha");
    t.finish();
}

/// A press near the shared edge of two adjacent wells paints nothing inside
/// the other well: the wave is clipped to its own well.
#[test]
fn a_wave_never_paints_inside_the_adjacent_well() {
    let beside = SizedBox::new(WIDTH, HEIGHT).child(Text::new("Beside"));
    let beside = InkWell::new().child(beside).on_tap(|_| {});
    let row = Row::new(vec![well().into_view().boxed(), beside.into_view().boxed()]);
    let mut t = mount_wide(tinted(row), 2 * WIDTH as u32);
    down(&mut t, WIDTH - 5.0, HEIGHT / 2.0);
    t.pump_for(ms(100));
    let painted = ink(&mut t);
    let mut wave_seen = false;
    for ink in &painted {
        let visible = match ink {
            Ink::Wave { visible, .. } => {
                wave_seen = true;
                visible
            }
            Ink::Layer { visible, .. } => visible,
        };
        let visible = visible.expect("ink is drawn under its well's clip");
        assert!(
            visible.right() <= WIDTH + 1e-6,
            "ink reaches {} inside the adjacent well: {painted:?}",
            visible.right()
        );
    }
    assert!(wave_seen, "the pressed well paints its wave: {painted:?}");
    lift(&mut t);
    t.finish();
}

/// `Pressed` set without a contact (a shared states controller, an
/// assistive activation) has no wave to carry it, so the state layer shows
/// it.
#[test]
fn a_press_without_a_wave_shows_the_pressed_state_layer() {
    let states = WidgetStatesController::default();
    let mut t = mount(tinted(well().states_controller(states.clone())));
    states.update(WidgetState::Pressed, true);
    t.pump();
    t.pump_for(ms(16));
    t.pump_for(ms(16));
    assert!(waves(&mut t).is_empty(), "no contact, no wave");
    let layers = layers(&mut t);
    assert_eq!(layers.len(), 1, "one state layer: {:?}", ink(&mut t));
    assert_close(layers[0], 0.10, "pressed state-layer alpha");
    t.finish();
}

/// A contact that moves past the touch slop stops being a tap: its wave
/// fades out at once from where its fade-in had got to, with no Up.
#[test]
fn a_contact_dragged_past_the_slop_cancels_its_wave() {
    let mut t = mount(tinted(well()));
    let pressed = now(&t).saturating_add(STEP);
    down(&mut t, 20.0, 20.0);
    t.pump_for(ms(30));
    assert_eq!(waves(&mut t).len(), 1, "the wave is fading in at 30 ms");
    let cancelled = now(&t).saturating_add(STEP);
    drag_to(&mut t, 90.0, 20.0);
    let reached = faded_in(pressed, cancelled);
    assert!(reached < 0.9, "part of the way in: {reached}");
    t.pump_for(ms(75).saturating_sub(STEP));
    let fading = waves(&mut t);
    assert_eq!(
        fading.len(),
        1,
        "the wave is fading out 75 ms after the drag"
    );
    assert_close(
        fading[0].2,
        0.10 * reached * faded_out(&mut t, cancelled),
        "wave alpha halfway through its fade-out",
    );
    lift(&mut t);
    t.finish();
}

/// A well too large for its wave's extent to be finite publishes no
/// non-finite geometry.
#[test]
fn a_huge_well_publishes_only_finite_ink() {
    let huge = 1.5e308;
    let mut t = mount(tinted(
        OverflowBox::new()
            .alignment(Alignment::TOP_LEFT)
            .max_width(huge)
            .max_height(huge)
            .child(
                InkWell::new()
                    .child(
                        SizedBox::new(huge, huge).child(
                            Align::new(Alignment::TOP_LEFT)
                                .child(SizedBox::new(40.0, 20.0).child(Text::new("Ink"))),
                        ),
                    )
                    .on_tap(|_| {}),
            ),
    ));
    down(&mut t, 10.0, 10.0);
    t.pump_for(ms(100));
    for command in &t.frame().draw_list() {
        match &command.op {
            DrawOp::Circle { center, radius, .. } => assert!(
                radius.is_finite()
                    && [
                        center.x - radius,
                        center.x + radius,
                        center.y - radius,
                        center.y + radius
                    ]
                    .iter()
                    .all(|edge| edge.is_finite()),
                "a wave publishes non-finite geometry: centre {center:?}, radius {radius}"
            ),
            DrawOp::Rect { rect, .. } => assert!(
                [rect.left(), rect.top(), rect.right(), rect.bottom()]
                    .iter()
                    .all(|edge| edge.is_finite()),
                "a state layer publishes non-finite geometry: {rect:?}"
            ),
            _ => {}
        }
    }
    lift(&mut t);
    t.finish();
}

/// A scope with no configuration turns the ripple and the state layer off,
/// even where the theme supplies a feedback colour.
#[test]
fn a_disabled_ripple_configuration_paints_no_feedback() {
    let mut t = mount(Theme::new(
        ThemeData::light(),
        RippleScope::new(None, well()),
    ));
    hover(&mut t, 50.0, 20.0);
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(100));
    let feedback: Vec<String> = t
        .frame()
        .draw_list()
        .iter()
        .filter(|command| matches!(command.op, DrawOp::Rect { .. } | DrawOp::Circle { .. }))
        .map(|command| format!("{:?}", command.op))
        .collect();
    assert!(feedback.is_empty(), "no feedback is painted: {feedback:?}");
    lift(&mut t);
    t.finish();
}

/// A contact that loses the arena without moving (a long press around the
/// well wins it) stops being a tap: its wave fades out at once.
#[test]
fn a_long_press_winning_the_arena_cancels_the_wave() {
    let mut t = mount(tinted(
        GestureDetector::new().on_long_press(|_| {}).child(well()),
    ));
    down(&mut t, 50.0, 20.0);
    // The long press holds the contact, so the well shows it as pressed at
    // the press timeout, and the wave paints a frame later.
    t.pump_for(ms(300));
    t.pump_for(ms(16));
    t.pump_for(ms(16));
    assert_eq!(waves(&mut t).len(), 1, "the press grows a wave");
    // The clock reaches the long press's 500 ms deadline on a frame, where it wins.
    t.pump_for(ms(500 - 332));
    let won = now(&t);
    t.pump_for(ms(75));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "the wave fades after the long press wins");
    // The deadline came due between the last two frames.
    let (early, late) = (TrackTime::from_nanos(won.as_nanos() - 16_000_000), won);
    let (least, most) = (faded_out(&mut t, early), faded_out(&mut t, late));
    let alpha = fading[0].2;
    assert!(
        0.10 * least - 2e-3 <= alpha && alpha <= 0.10 * most + 2e-3,
        "halfway through its fade-out, {alpha} is outside {least} to {most} of 0.10"
    );
    lift(&mut t);
    t.finish();
}

/// A press held on a well inside another well shows on the inner one, whose
/// tap a release runs: one wave, and the outer well's states hold no press.
/// Beside the inner well the outer one shows its own.
#[test]
fn a_press_shows_on_the_inner_of_two_wells() {
    let (inner, outer) = (
        WidgetStatesController::default(),
        WidgetStatesController::default(),
    );
    let small = InkWell::new()
        .states_controller(inner.clone())
        .on_tap(|_| {})
        .child(SizedBox::new(40.0, 20.0).child(Text::new("In")));
    let mut t = mount(tinted(
        InkWell::new()
            .states_controller(outer.clone())
            .on_tap(|_| {})
            .child(SizedBox::new(WIDTH, HEIGHT).child(Align::new(Alignment::CENTER).child(small))),
    ));
    let pressed =
        |states: &WidgetStatesController| states.value().contains_state(WidgetState::Pressed);
    for (x, on_inner) in [(50.0, true), (10.0, false)] {
        down(&mut t, x, 20.0);
        t.pump_for(ms(150));
        assert_eq!(pressed(&inner), on_inner, "the inner well at {x}");
        assert_eq!(pressed(&outer), !on_inner, "the outer well at {x}");
        let grown = waves(&mut t);
        assert_eq!(grown.len(), 1, "one wave at {x}: {grown:?}");
        lift(&mut t);
        t.pump_for(ms(600));
    }
    t.finish();
}

/// The well shows the one contact its tap recognizer tracks: a second
/// contact that lands while it is pending grows no wave, and the tracked one
/// fades once it moves past the slop.
#[test]
fn a_second_contact_grows_no_wave_beside_a_pending_tap() {
    let mut t = mount(tinted(well()));
    let first = HeldPointer::named("first", PointerDevice::Touch);
    let second = HeldPointer::named("second", PointerDevice::Touch);
    first.press(&mut t, LogicalPoint::new(20.0, 20.0));
    t.pump_for(ms(100));
    second.press(&mut t, LogicalPoint::new(80.0, 20.0));
    // The press shows at the win, and its wave paints two frames on.
    t.pump_for(ms(100));
    t.pump_for(ms(16));
    t.pump_for(ms(16));
    let pressing = waves(&mut t);
    assert_eq!(pressing.len(), 1, "one wave: {pressing:?}");
    assert!((pressing[0].0.x - 20.0).abs() < 1e-6, "it is the first's");
    let moved = now(&t).saturating_add(STEP);
    first.move_to(&mut t, LogicalPoint::new(70.0, 20.0));
    t.pump_for(ms(75).saturating_sub(STEP));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "the dragged contact's wave is fading");
    let left = faded_out(&mut t, moved);
    assert_close(fading[0].2, 0.10 * left, "the dragged contact's wave fades");
    first.release(&mut t);
    second.release(&mut t);
    t.finish();
}

/// The mouse whose buttons the tests press and release.
fn buttons() -> HeldPointer {
    HeldPointer::named("buttons", PointerDevice::Mouse)
}

/// Pressing and releasing another button while the primary is held (a
/// `ButtonChange` each way) keeps the press.
#[test]
fn releasing_another_button_leaves_the_primary_pressing() {
    let mut t = mount(tinted(well()));
    let mouse = buttons();
    let at = LogicalPoint::new(50.0, 20.0);
    mouse.press(&mut t, at);
    t.pump_for(ms(30));
    mouse.press_button(&mut t, at, PointerButton::Secondary);
    mouse.release_button(&mut t, PointerButton::Secondary);
    t.pump_for(ms(100));
    let held = waves(&mut t);
    assert_eq!(held.len(), 1, "the press keeps its wave");
    assert_close(held[0].2, 0.10, "the wave stays at the full pressed alpha");
    mouse.release(&mut t);
    t.finish();
}

/// The primary button coming up while another is still held ends the press,
/// though the contact goes on until that other button is released.
#[test]
fn a_primary_release_under_another_button_ends_the_press() {
    let mut t = mount(tinted(well()));
    let mouse = buttons();
    mouse.press(&mut t, LogicalPoint::new(50.0, 20.0));
    t.pump_for(ms(100));
    mouse.press_button(
        &mut t,
        LogicalPoint::new(50.0, 20.0),
        PointerButton::Secondary,
    );
    let released = now(&t);
    mouse.release(&mut t);
    t.pump_for(ms(75));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "the wave is fading");
    let left = faded_out(&mut t, released);
    assert_close(
        fading[0].2,
        0.10 * left,
        "wave alpha halfway through its fade-out",
    );
    mouse.release_button(&mut t, PointerButton::Secondary);
    t.finish();
}

/// Without a frame clock a wave cannot grow, so a press shows on the state
/// layer, as under reduced motion.
#[test]
fn a_well_without_a_frame_clock_shows_the_pressed_layer() {
    let mut t = mount(AnimationRegistryScope::detached(tinted(well())));
    down(&mut t, 50.0, 20.0);
    t.pump();
    assert_eq!(waves(&mut t), [], "no wave without a clock");
    let shown = layers(&mut t);
    assert_eq!(shown.len(), 1, "one state layer: {shown:?}");
    assert_close(shown[0], 0.10, "pressed state-layer alpha");
    lift(&mut t);
    t.finish();
}

/// Once a hover and a press have settled, the well records exactly what it
/// recorded idle: the painter is detached again.
#[test]
fn a_settled_well_detaches_its_painter() {
    let mut t = mount(tinted(well()));
    let ops = |t: &mut Tester| t.frame().draw_list().iter().count();
    let idle = ops(&mut t);
    hover(&mut t, 50.0, 20.0);
    t.pump_for(ms(16));
    assert!(ops(&mut t) > idle, "a hover paints its state layer");
    hover(&mut t, 500.0, 500.0);
    t.pump_for(ms(200));
    t.pump_for(ms(16));
    assert_eq!(ops(&mut t), idle, "a settled hover leaves nothing behind");
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(30));
    lift(&mut t);
    t.pump_for(ms(300));
    t.pump_for(ms(16));
    assert_eq!(ops(&mut t), idle, "a settled wave leaves nothing behind");
    t.finish();
}

/// The layer fades out of a hover with no frame from the tree, comes back from the colour shown
/// where the pointer returns midway, and stays once the first fade's end has passed; a fade that
/// runs to its end takes the painter off.
///
/// Red-check: do not hand the report on, and the painter stays.
/// ```diff
/// src/ripple.rs
/// -        self.indication.motion_settled(at);
/// +        let _ = at;
/// ```
/// Red-check: take the target for what is shown, and the fade is cut at its start.
/// ```diff
/// src/ripple.rs
/// -                !layer.target().is_transparent() || !layer.value().is_transparent()
/// +                !layer.target().is_transparent()
/// ```
#[test]
fn a_hover_fades_with_no_frame_of_the_tree() {
    let mut t = mount(tinted(well()));
    let painted = |t: &mut Tester| {
        let painters = (t.frame()).read_all::<Mounted<RenderInteractive>, bool>(|node| {
            node.configuration().painter().is_some()
        });
        painters.into_iter().any(|(_, painted)| painted)
    };
    assert!(!painted(&mut t));
    hover(&mut t, 50.0, 20.0);
    t.pump_for(ms(100));
    assert_close(layers(&mut t)[0], 0.08, "the hover");

    hover(&mut t, 500.0, 500.0);
    t.pump_for(ms(50));
    let fading = layers(&mut t);
    assert!(
        matches!(fading[..], [alpha] if 0.02 < alpha && alpha < 0.07),
        "part of the way out: {fading:?}"
    );
    assert_eq!(t.frame().report().pipeline.frames_produced, 0);

    hover(&mut t, 50.0, 20.0);
    t.pump_for(ms(300));
    assert_close(layers(&mut t)[0], 0.08, "the hover again");

    hover(&mut t, 500.0, 500.0);
    t.pump_for(ms(300));
    assert!(!painted(&mut t), "the painter came off");
    t.finish();
}

/// A press grows its wave, holds it at its last radius and fades it at the release, each with no
/// frame from the tree on the way; the painter comes off once the fade ends.
///
/// Red-check: a wave that has grown is told so while it fades
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/paint/settled_tracks.rs
/// -            if rests && !was_shown() && !hears_later() {
/// +            if rests && !was_shown() {
/// ```
#[test]
fn a_wave_grows_and_fades_with_no_frame_of_the_tree() {
    let mut t = mount(tinted(well()));
    let still = |t: &mut Tester| {
        let produced = t.frame().report().pipeline.frames_produced;
        assert_eq!(produced, 0, "the raster side alone moves the wave");
    };
    let only = |t: &mut Tester| match waves(t)[..] {
        [(_, radius, alpha)] => (radius, alpha),
        ref other => panic!("one wave: {other:?}"),
    };
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(40));
    let (early, faint) = only(&mut t);
    still(&mut t);
    t.pump_for(ms(60));
    let (later, _) = only(&mut t);
    still(&mut t);
    assert!(early + 1.0 < later, "from {early} to {later}");
    assert!(faint < 0.09, "part of the way in: {faint}");

    t.pump_for(ms(400));
    t.pump_for(ms(16));
    let end = 50.0_f64.hypot(20.0) + 10.0;
    let (held, full) = only(&mut t);
    assert_close(held, end, "a held wave stands at its last radius");
    assert_close(full, 0.10, "a held wave is at the full pressed alpha");

    let released = now(&t);
    lift(&mut t);
    t.pump_for(ms(75));
    still(&mut t);
    let (fading, half) = only(&mut t);
    assert_close(fading, end, "a fading wave does not shrink");
    let left = faded_out(&mut t, released);
    assert_close(half, 0.10 * left, "halfway through the fade-out");

    t.pump_for(ms(100));
    t.pump_for(ms(16));
    let painters = (t.frame()).read_all::<Mounted<RenderInteractive>, bool>(|node| {
        node.configuration().painter().is_some()
    });
    assert!(
        painters.iter().all(|(_, painted)| !painted),
        "the painter came off"
    );
    t.finish();
}

/// Where the raster side may not run a motion, under a slowed clock, an animation grows and fades
/// the wave by the same curves, stretched, a paint of the well at a frame.
#[test]
fn a_slowed_clock_animates_the_wave_in_the_tree() {
    let mut t = mount(tinted(well()));
    slow_down(&mut t);
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(100));
    let (_, early, faint) = waves(&mut t)[0];
    t.pump_for(ms(100));
    assert!(t.frame().report().pipeline.frames_produced > 0);
    let (_, later, fuller) = waves(&mut t)[0];
    assert!(early < later && faint < fuller, "{early} to {later}");
    lift(&mut t);
    t.pump_for(ms(1200));
    assert!(waves(&mut t).is_empty(), "the wave ran out");
    t.finish();
}

/// Ink over a child that paints its whole box is painted after it, and ink under it before it:
/// the one is seen and the other is covered.
///
/// Red-check: leave the order out, and the ink lies under the photo.
/// ```diff
/// src/ink_well.rs
/// -            node = node.drawing(Rc::new(painter), view.ink);
/// +            node = node.drawing(Rc::new(painter), PaintOrder::UnderChild);
/// ```
#[test]
fn ink_over_child_covers_a_photo() {
    const PHOTO: Color = Color::BLUE;
    for over in [false, true] {
        let photo = ColoredBox::new(PHOTO).child(labelled());
        let mut well = InkWell::new().child(photo).on_tap(|_| {});
        if over {
            well = well.ink_over_child();
        }
        let mut t = mount(tinted(well));
        assert!(!attached(&mut t));
        down(&mut t, 50.0, 20.0);
        t.pump_for(ms(300));
        assert_eq!(waves(&mut t).len(), 1);
        let shown = t.frame().shown_commands();
        let photo = (shown.iter())
            .position(
                |shown| matches!(&shown.command.op, DrawOp::Rect { paint, .. } if paint.color == PHOTO),
            )
            .expect("the photo");
        let wave = (shown.iter())
            .position(|shown| matches!(shown.command.op, DrawOp::Circle { .. }))
            .expect("the wave");
        assert_eq!(photo < wave, over, "photo at {photo}, wave at {wave}");
        lift(&mut t);
        t.pump_for(ms(400));
        assert!(!attached(&mut t), "the painter came off");
        t.finish();
    }
}

/// Whether a painter is attached.
fn attached(t: &mut Tester) -> bool {
    let painters = (t.frame()).read_all::<Mounted<RenderInteractive>, bool>(|node| {
        node.configuration().painter().is_some()
    });
    painters.into_iter().any(|(_, painted)| painted)
}

/// A wave the scene does not show as it ends gets no report from the raster side, and ends all the
/// same: motion reduced while it fades, a box too large for a wave.
#[test]
fn a_wave_the_scene_does_not_show_ends_too() {
    for reduced in [true, false] {
        let huge = OverflowBox::new()
            .alignment(Alignment::TOP_LEFT)
            .max_width(1.5e308)
            .max_height(1.5e308)
            .child(
                InkWell::new()
                    .child(
                        SizedBox::new(1.5e308, 1.5e308).child(
                            Align::new(Alignment::TOP_LEFT)
                                .child(SizedBox::new(40.0, 20.0).child(Text::new("Ink"))),
                        ),
                    )
                    .on_tap(|_| {}),
            );
        let mut t = if reduced {
            mount(tinted(well()))
        } else {
            mount(tinted(huge))
        };
        assert!(!attached(&mut t));
        down(&mut t, 10.0, 10.0);
        t.pump_for(ms(300));
        assert!(attached(&mut t));
        lift(&mut t);
        if reduced {
            t.platform().set_motion(MotionOverride::Reduce);
        }
        t.pump_for(ms(400));
        t.pump_for(ms(16));
        assert!(!attached(&mut t), "reduced: {reduced}");
        t.finish();
    }
}

/// A press that outlives the wave that carried it goes to the state layer as the wave ends.
#[test]
fn the_state_layer_takes_up_a_press_that_outlives_its_wave() {
    let states = WidgetStatesController::default();
    let mut t = mount(tinted(well().states_controller(states.clone())));
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(100));
    let held = states.hold_pressed();
    lift(&mut t);
    t.pump_for(ms(100));
    assert_eq!(waves(&mut t).len(), 1, "the wave fades");
    t.pump_for(ms(400));
    t.pump_for(ms(16));
    assert!(waves(&mut t).is_empty(), "the wave ran out");
    let layers = layers(&mut t);
    assert_eq!(layers.len(), 1, "one state layer: {:?}", ink(&mut t));
    assert_close(layers[0], 0.10, "the press on the state layer");
    drop(held);
    t.finish();
}

/// A wave held as the clock slows is let go by an animation at the slower pace, from where it is.
#[test]
fn a_wave_held_as_the_clock_slows_fades_at_the_slower_pace() {
    let mut t = mount(tinted(well()));
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(300));
    let (_, grown, _) = waves(&mut t)[0];
    slow_down(&mut t);
    lift(&mut t);
    t.pump_for(ms(200));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "a third of the way out: {fading:?}");
    assert_close(fading[0].1, grown, "the wave stands at its last radius");
    assert!(
        0.05 < fading[0].2 && fading[0].2 < 0.09,
        "part of the way out: {fading:?}"
    );
    t.pump_for(ms(600));
    assert!(waves(&mut t).is_empty(), "the wave ran out");
    t.finish();
}

/// Durations take four times as long from here on.
fn slow_down(t: &mut Tester) {
    let slowed = MotionPreference::from_duration_scale(4.0).expect("a valid scale");
    t.platform()
        .set_system_preferences(SystemPreferences::default().with_motion(slowed));
    t.pump_for(ms(16));
}

/// The state layer at rest, `None` while it moves.
fn resting(t: &mut Tester) -> Option<Color> {
    assert!(t.frame().tints().len() <= 1);
    if !t.frame().tints().is_empty() {
        return None;
    }
    t.frame()
        .draw_list()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::RRect { paint, .. } => Some(paint.color),
            _ => None,
        })
}

/// A state of another colour is entered in its own time at an equal strength, and left through the
/// colours between: 45 ms to a drag, 150 ms back to the hover.
///
/// Red-check: tell an entry by the strength of the colour, and the drag is on its way at 100 ms.
/// ```diff
/// src/ripple.rs
/// -            let entered = strength(effective) >= strength(self.layer_states_shown.get());
/// +            let entered = target.opacity() > layer.value().opacity();
/// ```
#[test]
fn a_state_of_another_colour_is_entered_in_its_own_time() {
    let (hovered, dragged) = (Color::BLUE.with_opacity(0.1), Color::RED.with_opacity(0.1));
    let states = WidgetStatesController::default();
    let mut t = mount(well().states_controller(states.clone()).overlay_color(
        WidgetStateProperty::resolve_with(move |states| {
            if states.contains_state(WidgetState::Dragged) {
                Some(dragged)
            } else {
                (states.contains_state(WidgetState::Hovered)).then_some(hovered)
            }
        }),
    ));
    states.update(WidgetState::Hovered, true);
    t.pump_for(ms(100));
    assert_eq!(resting(&mut t), Some(hovered));
    states.update(WidgetState::Dragged, true);
    t.pump_for(ms(100));
    assert_eq!(resting(&mut t), Some(dragged));

    states.update(WidgetState::Dragged, false);
    t.pump_for(ms(75));
    let [between] = t.frame().tints()[..] else {
        panic!("a moving layer");
    };
    assert!(
        between.red_f32() > 0.1 && between.blue_f32() > 0.1,
        "{between:?}"
    );
    t.pump_for(ms(100));
    assert_eq!(resting(&mut t), Some(hovered));
    t.finish();
}

/// A hover is entered in its own time after a stronger state that showed nothing.
///
/// Red-check: remember the states whose colour is none, and the hover that follows one is on
/// its way at 40 ms.
/// ```diff
/// src/ripple.rs
/// -                self.layer_states_shown.set(if target.is_transparent() {
/// -                    WidgetStates::default()
/// -                } else {
/// -                    effective
/// -                });
/// +                self.layer_states_shown.set(effective);
/// ```
#[test]
fn a_hover_after_a_state_that_shows_nothing_is_entered_in_its_own_time() {
    let hovered = Color::BLUE.with_opacity(0.1);
    let states = WidgetStatesController::default();
    let mut t = mount(well().states_controller(states.clone()).overlay_color(
        WidgetStateProperty::resolve_with(move |states| {
            (states.contains_state(WidgetState::Hovered)).then_some(hovered)
        }),
    ));
    states.update(WidgetState::Hovered, true);
    states.update(WidgetState::Dragged, true);
    t.pump_for(ms(100));
    assert_eq!(resting(&mut t), Some(hovered));
    states.update(WidgetState::Hovered, false);
    t.pump_for(ms(300));
    assert_eq!(resting(&mut t), None);
    states.update(WidgetState::Dragged, false);
    states.update(WidgetState::Hovered, true);
    t.pump_for(ms(40));
    assert_eq!(resting(&mut t), Some(hovered));
    // And again while the layer still fades out, before the well lets it go.
    states.update(WidgetState::Dragged, true);
    states.update(WidgetState::Hovered, false);
    t.pump_for(ms(40));
    states.update(WidgetState::Dragged, false);
    states.update(WidgetState::Hovered, true);
    t.pump_for(ms(40));
    assert_eq!(resting(&mut t), Some(hovered), "entered during the fade");
    t.finish();
}

/// A well at rest holds no running state-layer animation: mounted, it keeps no ticker running,
/// and once a hover has faded out it lets the layer's animation go again, so the window has no
/// ticker that asks for a frame. A controller registered and stopped asks for no frame, so it is
/// not what this test sees: the window's causes are what it reads of the frame registry.
#[test]
fn a_resting_well_holds_no_state_layer_animation() {
    let mut t = mount(tinted(well()));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a mounted well runs no animation"
    );

    hover(&mut t, 50.0, 20.0);
    t.pump_for(ms(16));
    assert_eq!(layers(&mut t).len(), 1, "the hover shows the state layer");

    hover(&mut t, 500.0, 500.0);
    for _ in 0..4 {
        t.pump_for(ms(100));
    }
    assert!(layers(&mut t).is_empty(), "the layer faded out");
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a well back at rest holds no running animation"
    );

    hover(&mut t, 50.0, 20.0);
    t.pump_for(ms(16));
    assert_eq!(
        layers(&mut t).len(),
        1,
        "the next hover starts a layer again"
    );
    t.finish();
}
