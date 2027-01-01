//! `Switch` mounted in a window: a tap reaches [`Switch::on_changed`] with `!value`, a
//! handler added across a root replacement makes the next tap interactive, its node reports its
//! role and toggle state, and the toggle motion.
//!
//! Complements `switch.rs`'s own unit tests (M3 default token-table probes,
//! thumb-radius selection, painter `should_repaint`). Each switch here is named the way an
//! application names one, by a `Semantics` label around it that its own node joins (ADR-0407),
//! since the end of a test audits the window and refuses an unnamed control.
//!
//! The toggle motion is read from the frame's draw list at virtual times, on the window's own
//! frame clock: the thumb circle's centre and radius and the track fill.
//!
//! **Not covered here:** the M3 default token-table branch
//! order/combined-state values, the widget -> theme -> default tier
//! precedence, `active_thumb_color`'s `!Disabled && Selected` gate and the
//! `colorScheme.surface` alpha blend (computed by
//! `resolve_switch_thumb_color`). No test asserts them. The colours of each
//! state are read in `selection_states_at_paint.rs`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{Switch, Theme, ThemeData};
use flui_painting::DrawOp;
use flui_protocol::wire::{CheckedState, Role};
use flui_sdk::animation::MotionOverride;
use flui_sdk::foundation::TextDirection;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::IntoView;
use flui_sdk::widgets::{Directionality, Semantics};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window a switch fills: its full tap target (track + M3 default horizontal padding),
/// 60 by 48.
fn switch_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(60, 48))
}

/// Every `Switch` needs a [`Theme`] ancestor (`Theme::of` panics without
/// one) — mirrors `tests/checkbox.rs`'s own `themed` helper — and a name.
fn themed(switch: Switch) -> Theme {
    Theme::new(
        ThemeData::light(),
        Semantics::new().label("Wi-Fi").child(switch),
    )
}

#[test]
fn tap_fires_on_changed_with_the_flipped_value() {
    let observed = Rc::new(RefCell::new(None));
    let recorder = Rc::clone(&observed);
    let mut t = Tester::mount_in(
        themed(Switch::new(false).on_changed(move |_ctx, next| {
            *recorder.borrow_mut() = Some(next);
        })),
        switch_window(),
    );

    t.tap(&find::text("Wi-Fi"));

    assert_eq!(
        *observed.borrow(),
        Some(true),
        "a tap on an off, enabled switch must fire on_changed(true)",
    );
    t.finish();
}

/// Same "handler-removal resync" class `tests/checkbox.rs` proves for `Checkbox`: `Switch`
/// shares its `WidgetStatesController` with the `InkWell` it builds, so adding `on_changed`
/// across a rebuild must flip `Disabled` and make the NEXT tap interactive. The disabled
/// switch's own swallow is read as its node's disabled state and the tap the agent refuses on
/// it; the `InkWell`-level swallow behavior itself is proven by `tests/ink_well.rs`'s
/// disabled-state coverage.
#[test]
fn disabled_switch_swallows_a_tap_then_resyncs_once_a_handler_is_added() {
    let taps = Rc::new(RefCell::new(0_u32));
    let switch = find::text("Wi-Fi");

    let mut t = Tester::mount_in(themed(Switch::new(false)), switch_window());
    assert!(t.read(&switch).disabled, "a switch without a handler");
    assert!(
        t.try_tap(&switch).is_err(),
        "a tap on a disabled switch is refused"
    );

    let counter = Rc::clone(&taps);
    t.replace_root(themed(Switch::new(false).on_changed(move |_ctx, _| {
        *counter.borrow_mut() += 1;
    })));
    t.tap(&switch);

    assert_eq!(
        *taps.borrow(),
        1,
        "adding on_changed on rebuild must make the very next tap interactive",
    );
    t.finish();
}

#[test]
fn mounted_switch_exports_its_role_and_toggle_state() {
    for (value, expected) in [(false, CheckedState::False), (true, CheckedState::True)] {
        let mut t = Tester::mount_in(
            themed(Switch::new(value).on_changed(|_ctx, _| {})),
            switch_window(),
        );
        let switch = t.read(&find::text("Wi-Fi"));
        assert_eq!(
            switch.role,
            Role::Switch,
            "the label names the switch's own node"
        );
        assert_eq!(switch.checked, Some(expected), "a switch set to {value}");
        t.finish();
    }
}

/// The thumb centre's x in the tap target with the track's inner ends at
/// 20 (start) and 40 (end): `(60 - 52) / 2 + 32 / 2` and that plus 20.
const THUMB_START_X: f64 = 20.0;
const THUMB_END_X: f64 = 40.0;
/// Half of the default 200 ms toggle.
const HALF_TOGGLE: Duration = Duration::from_millis(100);
/// Long enough for any default toggle to settle.
const SETTLE: Duration = Duration::from_secs(1);

/// What one frame of the switch painted.
#[derive(Debug, Clone, Copy)]
struct SwitchFrame {
    thumb_x: f64,
    thumb_radius: f64,
    track: Color,
}

fn painted_switch(t: &mut Tester) -> SwitchFrame {
    let ops = t.frame().draw_list();
    let (thumb_x, thumb_radius) = ops
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Circle { center, radius, .. } => Some((
                command.transform.transform_point(center.x, center.y).0,
                *radius,
            )),
            _ => None,
        })
        .expect("the switch paints its thumb as a circle");
    let track = ops
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::RRect { rrect, paint }
                if (command.payload(*rrect).width() - 52.0).abs() < 1e-9 =>
            {
                Some(paint.color)
            }
            _ => None,
        })
        .expect("the switch paints its 52-wide track");
    SwitchFrame {
        thumb_x,
        thumb_radius,
        track,
    }
}

fn animated_switch(value: bool, direction: TextDirection) -> impl IntoView {
    Directionality::new(
        direction,
        themed(Switch::new(value).on_changed(|_ctx, _| {})),
    )
}

/// Mounts an off switch under `policy`, turns it on and presents the first frame of the toggle:
/// the frame of the replaced root starts it, and its ticker first runs in the frame after; returns
/// the tester and the settled off frame.
fn toggled_on(direction: TextDirection, policy: MotionOverride) -> (Tester, SwitchFrame) {
    let mut t = Tester::mount_in(animated_switch(false, direction), switch_window());
    t.platform().set_motion(policy);
    t.pump();
    let off = painted_switch(&mut t);
    t.replace_root(animated_switch(true, direction));
    t.pump();
    (t, off)
}

fn strictly_between(value: f64, a: f64, b: f64) -> bool {
    value > a.min(b) + 1e-6 && value < a.max(b) - 1e-6
}

/// Half way through a toggle the thumb centre, the thumb radius and the
/// track colour are each strictly between their off and on values; right
/// to left mirrors the thumb's travel about the track's centre.
#[test]
fn a_toggle_is_strictly_between_its_ends_at_half_time_and_mirrored_in_rtl() {
    let mut halves = Vec::new();
    for (direction, off_x, on_x) in [
        (TextDirection::Ltr, THUMB_START_X, THUMB_END_X),
        (TextDirection::Rtl, THUMB_END_X, THUMB_START_X),
    ] {
        let (mut t, off) = toggled_on(direction, MotionOverride::Full);
        t.pump_for(HALF_TOGGLE);
        let half = painted_switch(&mut t);
        t.pump_for(SETTLE);
        let on = painted_switch(&mut t);

        assert!(
            (off.thumb_x - off_x).abs() < 1e-6 && (on.thumb_x - on_x).abs() < 1e-6,
            "{direction:?}: the thumb settles at {off_x} off and {on_x} on, got {off:?} and {on:?}"
        );
        assert!(
            strictly_between(half.thumb_x, off_x, on_x),
            "{direction:?}: half way the thumb is between {off_x} and {on_x}, got {}",
            half.thumb_x
        );
        assert!(
            strictly_between(half.thumb_radius, 8.0, 12.0),
            "{direction:?}: half way the thumb radius is between 8 and 12, got {}",
            half.thumb_radius
        );
        assert!(
            half.track != off.track && half.track != on.track,
            "{direction:?}: half way the track is neither its off colour {:?} nor its on colour \
             {:?}, got {:?}",
            off.track,
            on.track,
            half.track
        );
        halves.push(half.thumb_x);
        t.finish();
    }
    let centre = f64::midpoint(THUMB_START_X, THUMB_END_X);
    assert!(
        ((halves[0] - centre) + (halves[1] - centre)).abs() < 1e-6,
        "right to left mirrors the half-way thumb about {centre}: {halves:?}"
    );
}

/// Turning a switch back off part way through turning it on continues from
/// the shown thumb position instead of jumping to an end.
#[test]
fn reversing_a_toggle_mid_flight_continues_from_the_shown_position() {
    let mut t = Tester::mount_in(animated_switch(false, TextDirection::Ltr), switch_window());
    t.replace_root(animated_switch(true, TextDirection::Ltr));
    t.pump_for(HALF_TOGGLE);
    let shown = painted_switch(&mut t).thumb_x;
    assert!(
        strictly_between(shown, THUMB_START_X, THUMB_END_X),
        "the toggle is in flight, got {shown}"
    );

    t.replace_root(animated_switch(false, TextDirection::Ltr));
    let reversed = painted_switch(&mut t).thumb_x;
    assert!(
        (reversed - shown).abs() < 0.5,
        "reversing keeps the shown thumb at {shown}, got {reversed}"
    );
    // The reversal inherits the thumb's velocity, so the next frame stays
    // close by rather than jumping, and the thumb then heads back.
    t.pump_for(Duration::from_millis(16));
    let next = painted_switch(&mut t).thumb_x;
    assert!(
        (next - reversed).abs() < 4.0,
        "the frame after reversing stays near {reversed}, got {next}"
    );
    // A reversal is shortened by what was already travelled (about half).
    t.pump_for(Duration::from_millis(40));
    let returning = painted_switch(&mut t).thumb_x;
    assert!(
        returning < reversed && returning > THUMB_START_X,
        "the reversed thumb heads back toward {THUMB_START_X} from {reversed}, got {returning}"
    );
    t.pump_for(SETTLE);
    assert!(
        (painted_switch(&mut t).thumb_x - THUMB_START_X).abs() < 1e-6,
        "the reversed toggle settles off"
    );
    t.finish();
}

/// Under reduced motion the first frame after a toggle shows the new value,
/// where full motion is still at the start of its run.
#[test]
fn reduced_motion_shows_a_toggle_on_its_first_frame() {
    let (mut t, _) = toggled_on(TextDirection::Ltr, MotionOverride::Full);
    let full = painted_switch(&mut t);
    t.finish();
    assert!(
        full.thumb_x < THUMB_END_X - 1e-6,
        "full motion has not arrived on the first frame, got {full:?}"
    );

    let (mut t, _) = toggled_on(TextDirection::Ltr, MotionOverride::Reduce);
    let reduced = painted_switch(&mut t);
    t.finish();
    assert!(
        (reduced.thumb_x - THUMB_END_X).abs() < 1e-6 && (reduced.thumb_radius - 12.0).abs() < 1e-6,
        "reduced motion shows the on thumb at once, got {reduced:?}"
    );
}
