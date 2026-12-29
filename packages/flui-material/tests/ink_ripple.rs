//! `InkWell`'s state layer and ripple, read from the recorded display list on
//! virtual time: the M3 state-layer alpha, the wave's radius and fade timing,
//! clipping to the well, reduced motion and a disabled configuration.
//!
//! Input goes through the window's input path. A touch contact's press and release each land at
//! the instant they are played, with a frame at that instant, so the timings below count from
//! them; a move lasts one input step ([`STEP`]) before its frame, and the waits after a move
//! count that step in. Each well holds a label, as an application's well shows content a reader
//! can speak.
//!
//! One test stays on the widget harness: a well without a frame clock, which the scenario
//! tester's window always installs.

use std::time::Duration;

use flui_material::{InkWell, RippleConfiguration, RippleScope, StateLayerAlpha, Theme, ThemeData};
use flui_objects::RenderCustomPaint;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{PointerButton, PointerDevice, STEP};
use flui_sdk::animation::MotionOverride;
use flui_sdk::geometry::{Point, Rect};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{Alignment, DrawOp};
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Align, GestureDetector, OverflowBox, Row, SizedBox, Text, WidgetState, WidgetStateProperty,
    WidgetStatesController,
};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};

use crate::common::{lay_out, tight};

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

/// Every rect and circle painted in the tint, with the part its clip lets
/// through: the clip stack follows `Save`/`Restore` and each clip's bounds.
fn ink(t: &mut Tester) -> Vec<Ink> {
    let mut clips: Vec<Option<Rect>> = vec![None];
    let mut painted = Vec::new();
    // White ink takes the colour of the tint around it.
    let mut tints = t.frame().tints().into_iter();
    let clip_to = |current: Option<Rect>, bounds: Rect| match current {
        Some(clip) => Some(
            clip.intersect(&bounds)
                .unwrap_or(Rect::from_ltwh(0.0, 0.0, 0.0, 0.0)),
        ),
        None => Some(bounds),
    };
    for command in &t.frame().draw_list() {
        let current = *clips
            .last()
            .expect("BUG: the root clip level is never popped");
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
                    let color = tints.next().expect("white ink stands in a tint");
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
                    alpha: f64::from(color.opacity()),
                    visible: clip_to(current, to_root(bounds)),
                });
            }
            DrawOp::Circle {
                center,
                radius,
                paint,
            } if tinted(paint.color) => {
                let (x, y) = command.transform.transform_point(center.x, center.y);
                let bounds = Rect::from_ltwh(x - radius, y - radius, radius * 2.0, radius * 2.0);
                painted.push(Ink::Wave {
                    center: Point::new(x, y),
                    radius: *radius,
                    alpha: f64::from(paint.color.opacity()),
                    visible: clip_to(current, bounds),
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

/// A settled hover paints the shape at the hover token times the tint's
/// alpha, and no wave.
pub fn a_settled_hover_paints_the_hover_state_layer() {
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
pub fn a_held_press_grows_a_wave_between_its_start_and_end_radius() {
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
pub fn a_quick_release_finishes_the_fade_in_before_fading_out() {
    let mut t = mount(tinted(well()));
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(30));
    lift(&mut t);
    t.pump_for(ms(45));
    let at_fade_in = waves(&mut t);
    assert_eq!(at_fade_in.len(), 1, "the wave is visible at 75 ms");
    assert_close(
        at_fade_in[0].2,
        0.10,
        "wave alpha when its fade-in completes",
    );
    assert!(
        layers(&mut t).is_empty(),
        "while the wave runs it carries the press, not the state layer: {:?}",
        ink(&mut t)
    );
    t.pump_for(ms(75));
    let halfway = waves(&mut t);
    assert_eq!(halfway.len(), 1, "the wave is fading at 150 ms");
    assert_close(
        halfway[0].2,
        0.05,
        "wave alpha halfway through its fade-out",
    );
    t.pump_for(ms(80));
    assert!(
        waves(&mut t).is_empty(),
        "the wave is gone after its fade-out"
    );
    t.finish();
}

/// A cancelled contact fades out at once, from where its fade-in had got to.
pub fn a_cancelled_press_fades_out_at_once() {
    let mut t = mount(tinted(well()));
    down(&mut t, 50.0, 20.0);
    t.pump_for(ms(30));
    let at_cancel = waves(&mut t);
    assert_eq!(at_cancel.len(), 1, "the wave is fading in at 30 ms");
    let reached = at_cancel[0].2;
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
        reached / 2.0,
        "wave alpha halfway through its fade-out",
    );
    t.finish();
}

/// Reduced motion paints the pressed state layer and no expanding circle,
/// both while the contact is held and after the tap.
pub fn reduced_motion_paints_the_state_layer_without_a_wave() {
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
pub fn a_wave_never_paints_inside_the_adjacent_well() {
    let row = Row::new(vec![well().into_view().boxed(), well().into_view().boxed()]);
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
pub fn a_press_without_a_wave_shows_the_pressed_state_layer() {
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
pub fn a_contact_dragged_past_the_slop_cancels_its_wave() {
    let mut t = mount(tinted(well()));
    down(&mut t, 20.0, 20.0);
    t.pump_for(ms(30));
    let at_drag = waves(&mut t);
    assert_eq!(at_drag.len(), 1, "the wave is fading in at 30 ms");
    let reached = at_drag[0].2;
    drag_to(&mut t, 90.0, 20.0);
    t.pump_for(ms(75).saturating_sub(STEP));
    let fading = waves(&mut t);
    assert_eq!(
        fading.len(),
        1,
        "the wave is fading out 75 ms after the drag"
    );
    assert_close(
        fading[0].2,
        reached / 2.0,
        "wave alpha halfway through its fade-out",
    );
    lift(&mut t);
    t.finish();
}

/// A well too large for its wave's extent to be finite publishes no
/// non-finite geometry.
pub fn a_huge_well_publishes_only_finite_ink() {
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
pub fn a_disabled_ripple_configuration_paints_no_feedback() {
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
pub fn a_long_press_winning_the_arena_cancels_the_wave() {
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
    t.pump_for(ms(75));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "the wave fades after the long press wins");
    assert_close(fading[0].2, 0.05, "wave alpha halfway through its fade-out");
    lift(&mut t);
    t.finish();
}

/// The well shows the one contact its tap recognizer tracks: a second
/// contact that lands while it is pending grows no wave, and the tracked one
/// fades once it moves past the slop.
pub fn a_second_contact_grows_no_wave_beside_a_pending_tap() {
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
    first.move_to(&mut t, LogicalPoint::new(70.0, 20.0));
    t.pump_for(ms(75).saturating_sub(STEP));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "the dragged contact's wave is fading");
    assert_close(fading[0].2, 0.05, "the dragged contact's wave fades");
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
pub fn releasing_another_button_leaves_the_primary_pressing() {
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
pub fn a_primary_release_under_another_button_ends_the_press() {
    let mut t = mount(tinted(well()));
    let mouse = buttons();
    mouse.press(&mut t, LogicalPoint::new(50.0, 20.0));
    t.pump_for(ms(100));
    mouse.press_button(
        &mut t,
        LogicalPoint::new(50.0, 20.0),
        PointerButton::Secondary,
    );
    mouse.release(&mut t);
    t.pump_for(ms(75));
    let fading = waves(&mut t);
    assert_eq!(fading.len(), 1, "the wave is fading");
    assert_close(fading[0].2, 0.05, "wave alpha halfway through its fade-out");
    mouse.release_button(&mut t, PointerButton::Secondary);
    t.finish();
}

/// Without a frame clock a wave cannot grow, so a press shows on the state
/// layer, as under reduced motion.
///
/// Stays on the widget harness: its subject is a well under a detached `VsyncScope`, and the
/// scenario tester's window installs its own frame clock, which a test does not wrap.
pub fn a_well_without_a_frame_clock_shows_the_pressed_layer() {
    let mut laid = lay_out(VsyncScope::detached(tinted(well())), tight(WIDTH, HEIGHT));
    laid.pump_for(ms(16));
    laid.dispatch_pointer_down(50.0, 20.0);
    laid.tick();
    laid.pump_for(ms(16));
    let layers: Vec<f64> = laid
        .draw_ops()
        .into_iter()
        .filter_map(|command| match command.op {
            DrawOp::RRect { paint, .. } if paint.color.with_opacity(1.0) == TINT => {
                Some(f64::from(paint.color.opacity()))
            }
            _ => None,
        })
        .collect();
    let waves = laid
        .draw_ops()
        .into_iter()
        .filter(|command| matches!(command.op, DrawOp::Circle { .. }))
        .count();
    assert_eq!(waves, 0, "no wave without a clock");
    assert_eq!(layers.len(), 1, "one state layer: {layers:?}");
    assert_close(layers[0], 0.10, "pressed state-layer alpha");
    laid.dispatch_pointer_up(50.0, 20.0);
}

/// Once a hover and a press have settled, the well records exactly what it
/// recorded idle: the painter is detached again.
pub fn a_settled_well_detaches_its_painter() {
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
/// -        self.indication.layer_settled(at);
/// +        let _ = at;
/// ```
/// Red-check: take the target for what is shown, and the fade is cut at its start.
/// ```diff
/// src/ripple.rs
/// -                (layer.as_ref()).is_some_and(|layer| !layer.value().is_transparent())
/// +                (layer.as_ref()).is_some_and(|layer| !layer.target().is_transparent())
/// ```
pub fn a_hover_fades_with_no_frame_of_the_tree() {
    let mut t = mount(tinted(well()));
    let painted = |t: &mut Tester| {
        let painters =
            (t.frame()).read_all::<RenderCustomPaint, bool>(|node| node.painter().is_some());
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
pub fn a_state_of_another_colour_is_entered_in_its_own_time() {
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
/// Red-check: remember the states whose colour is none, and the hover is on its way at 40 ms.
pub fn a_hover_after_a_state_that_shows_nothing_is_entered_in_its_own_time() {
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
    t.finish();
}

/// A well at rest holds no running state-layer animation: mounted, it keeps no ticker running,
/// and once a hover has faded out it lets the layer's animation go again, so the window has no
/// ticker that asks for a frame. A controller registered and stopped asks for no frame, so it is
/// not what this test sees: the window's causes are what it reads of the frame registry.
pub fn a_resting_well_holds_no_state_layer_animation() {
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
