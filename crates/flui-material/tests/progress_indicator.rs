//! `LinearProgressIndicator` on virtual time: the indeterminate bars against
//! Material 3's published timing (1750 ms cycle; bar ends delayed 0, 250, 650
//! and 900 ms, running 1000, 1000, 850 and 850 ms with emphasized-accelerate
//! easing), and the switch to a determinate fraction.
//!
//! The tests on the scenario tester read the window's own frame registry through the causes it
//! names: a ticker that runs keeps the window busy, and a controller registered but stopped asks
//! for no frame, so it is not what they see.

use flui_animation::__runtime::AnimationRegistryDriver;
use std::time::Duration;

use flui_protocol::wire::Role as WireRole;
use flui_sdk::animation::{Cubic, Curve, MotionClock, MotionOverride};
use flui_sdk::foundation::TextDirection;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::{MotionPreference, SystemPreferences};
use flui_sdk::view::environment::AnimationRegistryScope;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Directionality, SizedBox, TickerMode};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

use flui_material::{LinearProgressIndicator, Theme, ThemeData};

const WIDTH: f64 = 240.0;
const HEIGHT: f64 = 4.0;

/// In pixels, what a bar moves in the time between a time asked for and the tick of the display
/// that shows it: one every 16.667 ms, so up to 0.04 ms after a time 60 Hz meets. In the tick
/// before it a bar moves by whole pixels.
const NEAR: f64 = 0.05;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// Where one bar end is at `t` ms into a cycle: 0 before its delay, then
/// `cubic-bezier(0.3, 0, 0.8, 0.15)` of its own progress, then 1.
fn bar_end(t: f64, delay: f64, duration: f64) -> f64 {
    let local = ((t - delay) / duration).clamp(0.0, 1.0);
    Cubic::new(0.3, 0.0, 0.8, 0.15).transform(local)
}

/// The two bars, as `(tail, head)` fractions of the width, at `t` ms.
fn expected_bars(t: f64) -> [(f64, f64); 2] {
    [
        (bar_end(t, 250.0, 1000.0), bar_end(t, 0.0, 1000.0)),
        (bar_end(t, 900.0, 850.0), bar_end(t, 650.0, 850.0)),
    ]
}

/// The bars run through Material 3's cycle on the window's clock.
#[test]
fn indeterminate_bars_follow_the_published_timing() {
    let mut t = mount_bar(TextDirection::Ltr, LinearProgressIndicator::new());
    let mut now = 0;
    // A delay's plateau, a run's end, both bars at once, the second bar
    // alone, and the next cycle's start.
    for at in [50, 200, 250, 1000, 1100, 1250, 1600, 1700, 1800, 1950] {
        t.pump_for(ms(at - now));
        now = at;
        assert_bars_at(&mut t, at % 1750);
    }
    t.finish_unchecked(RUNS);
}

/// A mounted indicator moves to the frame registry its scope names, and leaves the one it had. A
/// new registry may count from another instant: its first tick keeps the phase that is painted,
/// and the next ones move on from there.
#[test]
fn a_retained_indicator_moves_to_another_registry_in_its_phase() {
    let (first, second) = (
        AnimationRegistryDriver::new(),
        AnimationRegistryDriver::new(),
    );
    let tick = |driver: &AnimationRegistryDriver, seconds: f64| {
        driver.tick_all(&MotionClock::new().frame(Duration::from_secs_f64(seconds)));
    };
    let under = |driver: &AnimationRegistryDriver| {
        AnimationRegistryScope::new(
            driver.animation_registry().clone(),
            view(TextDirection::Ltr, LinearProgressIndicator::new()),
        )
    };
    let mut t = Tester::mount_in(under(&first), window());
    assert_eq!(first.animation_registry().len(), 1);
    tick(&first, 0.0);
    tick(&first, 0.2);
    t.pump();
    assert_bars_at(&mut t, 200);

    t.replace_root(under(&second));
    assert!(
        first.animation_registry().is_empty(),
        "it leaves its old registry"
    );
    assert_eq!(second.animation_registry().len(), 1);
    assert_bars_at(&mut t, 200);
    tick(&second, 50.0);
    t.pump();
    assert_bars_at(&mut t, 200);
    tick(&second, 50.25);
    t.pump();
    assert_bars_at(&mut t, 450);

    t.replace_root(under(&first));
    assert!(
        second.animation_registry().is_empty(),
        "and the one it moved to"
    );
    assert_eq!(first.animation_registry().len(), 1);
    t.replace_root(SizedBox::shrink());
    assert!(
        first.animation_registry().is_empty(),
        "an unmounted indicator is in none"
    );
    t.finish();
}

/// The light theme's primary color, which the bars paint in.
fn primary() -> Color {
    ThemeData::light().color_scheme.primary
}

/// `indicator` under the light theme, laid out in `direction`.
fn view(direction: TextDirection, indicator: LinearProgressIndicator) -> impl View {
    Directionality::new(direction, Theme::new(ThemeData::light(), indicator))
}

/// A window the size of the bar.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(WIDTH as u32, HEIGHT as u32))
}

/// `indicator` mounted in `direction`. A run the mount starts is anchored on the mount's frame,
/// so times below count from it; a run a later frame starts is anchored on the frame after it,
/// where its first tick comes.
fn mount_bar(direction: TextDirection, indicator: LinearProgressIndicator) -> Tester {
    Tester::mount_in(view(direction, indicator), window())
}

/// The bars the last frame painted in the primary color, as `(left, right)` in pixels.
fn bars(t: &mut Tester) -> Vec<(f64, f64)> {
    let primary = primary();
    t.frame()
        .shown_commands()
        .into_iter()
        .filter_map(|shown| match &shown.command.op {
            DrawOp::RRect { rrect, paint } if paint.color == primary => {
                let bar = shown.command.payload(*rrect).rect;
                Some((bar.left(), bar.right()))
            }
            _ => None,
        })
        .collect()
}

/// The bars at `at` ms into a cycle, as [`expected_bars`] places them.
fn assert_bars_at(t: &mut Tester, at: u64) {
    let painted = bars(t);
    let expected: Vec<(f64, f64)> = expected_bars(at as f64)
        .into_iter()
        .filter(|(tail, head)| head > tail)
        .map(|(tail, head)| (tail * WIDTH, head * WIDTH))
        .collect();
    assert_eq!(painted.len(), expected.len(), "{at} ms: {painted:?}");
    for (bar, want) in painted.iter().zip(&expected) {
        assert!(
            (bar.0 - want.0).abs() < NEAR && (bar.1 - want.1).abs() < NEAR,
            "{at} ms: painted {bar:?}, expected {want:?}"
        );
    }
}

/// The value assistive technology reads for the one progress bar, which carries `label`.
fn announced(t: &mut Tester, label: &str) -> Option<String> {
    let node = t.read(&find::role(WireRole::ProgressIndicator));
    assert_eq!(node.name.as_deref(), Some(label), "the indicator's label");
    node.value
}

/// The indicator runs for as long as it is mounted, so the end does not wait for it to settle.
const RUNS: &str = "an indeterminate indicator runs for as long as it is mounted";

#[test]
fn switching_to_a_value_stops_the_bars() {
    let mut t = mount_bar(TextDirection::Ltr, LinearProgressIndicator::new());
    t.pump_for(ms(1749));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "indeterminate: running"
    );
    t.replace_root(view(
        TextDirection::Ltr,
        LinearProgressIndicator::new().value(Some(0.25)),
    ));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "determinate: the controller is released"
    );
    assert_eq!(bars(&mut t), [(0.0, 60.0)]);
    t.pump_for(ms(500));
    assert_eq!(bars(&mut t), [(0.0, 60.0)]);
    t.replace_root(view(TextDirection::Ltr, LinearProgressIndicator::new()));
    t.pump();
    assert_bars_at(&mut t, 0);
    t.pump_for(ms(200));
    assert_bars_at(&mut t, 200);
    t.finish_unchecked(RUNS);
}

/// An indicator mounted with a value runs nothing; turned indeterminate, it
/// starts its bars from the start of a cycle on the next frame and runs them.
#[test]
fn a_value_turned_indeterminate_starts_the_bars() {
    let mut t = mount_bar(
        TextDirection::Ltr,
        LinearProgressIndicator::new().value(Some(0.25)),
    );
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "determinate: nothing runs"
    );
    assert_eq!(bars(&mut t), [(0.0, 60.0)]);
    t.replace_root(view(TextDirection::Ltr, LinearProgressIndicator::new()));
    t.pump();
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "indeterminate: running"
    );
    assert_bars_at(&mut t, 0);
    t.pump_for(ms(200));
    assert_bars_at(&mut t, 200);
    t.finish_unchecked(RUNS);
}

#[test]
fn values_outside_the_range_are_clamped() {
    for (value, right) in [(Some(-1.0), 0.0), (Some(f64::NAN), 0.0), (Some(3.0), WIDTH)] {
        let mut t = mount_bar(
            TextDirection::Ltr,
            LinearProgressIndicator::new().value(value),
        );
        let painted = bars(&mut t);
        let painted_right = painted.first().map_or(0.0, |bar| bar.1);
        assert_eq!(painted_right, right, "{value:?}");
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "a value runs no controller"
        );
        t.finish();
    }
}

#[test]
fn right_to_left_progress_starts_at_the_right() {
    let mut t = mount_bar(
        TextDirection::Rtl,
        LinearProgressIndicator::new().value(Some(0.25)),
    );
    assert_eq!(bars(&mut t), [(180.0, 240.0)]);
    t.finish();

    let mut t = mount_bar(TextDirection::Rtl, LinearProgressIndicator::new());
    t.pump_for(ms(1100));
    let painted = bars(&mut t);
    // Both bars are on the track at 1100 ms; each is its LTR span mirrored
    // about the centre.
    let expected: Vec<(f64, f64)> = expected_bars(1100.0)
        .into_iter()
        .map(|(tail, head)| (WIDTH - head * WIDTH, WIDTH - tail * WIDTH))
        .collect();
    assert_eq!(painted.len(), 2, "{painted:?}");
    for (bar, want) in painted.iter().zip(&expected) {
        assert!(
            (bar.0 - want.0).abs() < NEAR && (bar.1 - want.1).abs() < NEAR,
            "painted {bar:?}, expected {want:?}"
        );
    }
    t.finish_unchecked(RUNS);
}

/// The raster side moves the bars with no frame of the tree, and the tree goes on from where they
/// stood, at the same places, once durations are scaled.
#[test]
fn the_bars_move_without_the_tree_and_with_it_alike() {
    let mut t = mount_bar(TextDirection::Ltr, LinearProgressIndicator::new());
    for _ in 0..2 {
        t.pump_for(ms(550));
        let made = t.frame().report().pipeline.frames_produced;
        assert_eq!(made, 0, "the tree made a frame");
    }
    assert_bars_at(&mut t, 1100);

    // It goes on from where it stood at the frame that takes it over, at half the speed.
    let shown = |t: &mut Tester| {
        let at = t.frame().shown_at().expect("a frame is shown");
        at.as_nanos() / 1_000_000
    };
    let before = shown(&mut t);
    let slowed = MotionPreference::from_duration_scale(2.0).expect("a valid scale");
    t.platform()
        .set_system_preferences(SystemPreferences::default().with_motion(slowed));
    t.pump_for(ms(16));
    let taken_over = 1100 + shown(&mut t) - before;
    assert_bars_at(&mut t, taken_over);
    t.pump_for(ms(240));
    let made = t.frame().report().pipeline.frames_produced;
    assert!(made > 0, "nobody moved the bars");
    assert_bars_at(&mut t, taken_over + 120);
    t.finish_unchecked(RUNS);
}

/// In a box higher than the indicator the bars are as thick as their track and lie on it, whoever
/// draws them.
#[test]
fn the_bars_are_as_thick_as_the_track_in_a_higher_box() {
    let scheme = ThemeData::light().color_scheme;
    let colors = [scheme.primary, scheme.secondary_container];
    let sides = |t: &mut Tester, state: &str| {
        let shown = t.frame().shown_commands();
        let mut seen = [0; 2];
        for shown in shown {
            let DrawOp::RRect { rrect, paint } = &shown.command.op else {
                continue;
            };
            let Some(of) = colors.iter().position(|color| *color == paint.color) else {
                continue;
            };
            let rect = shown.command.payload(*rrect).rect;
            seen[of] += 1;
            assert_eq!(
                (rect.top(), rect.bottom()),
                (8.0, 12.0),
                "{state}: {rect:?}"
            );
        }
        assert!(seen.iter().all(|seen| *seen > 0), "{state}: {seen:?}");
    };
    for (value, state) in [(Some(0.5), "determinate"), (None, "by the raster side")] {
        let indicator = LinearProgressIndicator::new().value(value);
        let higher = TestWindow::new(WindowSpec::new(WIDTH as u32, 20));
        let mut t = Tester::mount_in(view(TextDirection::Ltr, indicator), higher);
        t.pump_for(ms(1100));
        sides(&mut t, state);
        if value.is_none() {
            let slowed = MotionPreference::from_duration_scale(2.0).expect("a valid scale");
            t.platform()
                .set_system_preferences(SystemPreferences::default().with_motion(slowed));
            t.pump_for(ms(16));
            sides(&mut t, "by the tree");
            t.platform().set_motion(MotionOverride::Reduce);
            t.pump_for(ms(16));
            sides(&mut t, "still");
        }
        t.finish_unchecked(RUNS);
    }
}

/// With both bars on the track, the track stops a gap short of each of them on either side.
#[test]
fn the_track_is_cut_around_both_indeterminate_bars() {
    const GAP: f64 = 4.0;
    let track = ThemeData::light().color_scheme.secondary_container;
    let [(first_tail, _), (second_tail, second_head)] = expected_bars(1100.0);
    let pieces = [
        (0.0, second_tail * WIDTH - GAP),
        (second_head * WIDTH + GAP, first_tail * WIDTH - GAP),
    ];
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let mut t = mount_bar(direction, LinearProgressIndicator::new());
        t.pump_for(ms(1100));
        let painted: Vec<(f64, f64)> = t
            .frame()
            .shown_commands()
            .into_iter()
            .filter_map(|shown| match &shown.command.op {
                DrawOp::RRect { rrect, paint } if paint.color == track => {
                    let bar = shown.command.payload(*rrect).rect;
                    Some((bar.left(), bar.right()))
                }
                _ => None,
            })
            .collect();
        let expected = pieces.map(|(from, to)| match direction {
            TextDirection::Ltr => (from, to),
            TextDirection::Rtl => (WIDTH - to, WIDTH - from),
        });
        assert_eq!(painted.len(), expected.len(), "{direction:?}: {painted:?}");
        for (piece, want) in painted.iter().zip(&expected) {
            assert!(
                (piece.0 - want.0).abs() < NEAR && (piece.1 - want.1).abs() < NEAR,
                "{direction:?}: painted {piece:?}, expected {want:?}"
            );
        }
        t.finish_unchecked(RUNS);
    }
}

#[test]
fn negative_zero_announces_zero_percent() {
    let mut t = mount_bar(
        TextDirection::Ltr,
        LinearProgressIndicator::new().value(Some(-0.0)),
    );
    assert_eq!(announced(&mut t, "Loading").as_deref(), Some("0%"));
    t.finish();
}

#[test]
fn announced_as_progress() {
    let mut t = mount_bar(
        TextDirection::Ltr,
        LinearProgressIndicator::new()
            .value(Some(0.4))
            .label("Upload"),
    );
    assert_eq!(announced(&mut t, "Upload").as_deref(), Some("40%"));
    t.finish();

    let mut t = mount_bar(TextDirection::Ltr, LinearProgressIndicator::new());
    let _ = announced(&mut t, "Loading");
    t.finish_unchecked(RUNS);
}

/// The default label is the scope's: "Wird geladen" under a German `Localizations` that binds
/// a pack of `WidgetsMessages`; the percentage, which the pack leaves out, is the source's.
#[test]
fn an_indicator_is_labelled_in_the_scopes_language() {
    let mut t = Tester::mount_in(
        crate::common::in_german(view(
            TextDirection::Ltr,
            LinearProgressIndicator::new().value(Some(0.4)),
        )),
        window(),
    );
    assert_eq!(announced(&mut t, "Wird geladen").as_deref(), Some("40%"));
    t.finish();
}

/// Each case sets the motion policy before the indicator mounts or while it runs, then reads
/// the parked bars, the window's tickers and the announcement.
mod reduced_motion_keeps_visible_loading_without_continuation {
    use super::*;

    #[test]
    fn live_ltr() {
        policy_case(TextDirection::Ltr, false);
    }

    #[test]
    fn live_rtl() {
        policy_case(TextDirection::Rtl, false);
    }

    #[test]
    fn initial_ltr() {
        policy_case(TextDirection::Ltr, true);
    }

    #[test]
    fn initial_rtl() {
        policy_case(TextDirection::Rtl, true);
    }

    fn policy_case(direction: TextDirection, initially_reduced: bool) {
        let mut t = Tester::mount_in(SizedBox::shrink(), window());
        t.platform().set_motion(if initially_reduced {
            MotionOverride::Reduce
        } else {
            MotionOverride::Full
        });
        t.replace_root(view(direction, LinearProgressIndicator::new()));
        t.pump();
        if !initially_reduced {
            t.pump_for(ms(200));
            t.platform().set_motion(MotionOverride::Reduce);
            t.pump();
        }
        let stopped = bars(&mut t);
        assert!(
            !stopped.is_empty(),
            "static unknown-total loading stays visible"
        );
        assert_eq!(
            stopped,
            [(90.0, 150.0)],
            "unknown work is centered, not a fraction filled"
        );
        t.pump_for(ms(350));
        assert_eq!(bars(&mut t), stopped, "Reduce stops visible motion");
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "a parked indicator needs no continuation"
        );
        assert_eq!(
            announced(&mut t, "Loading"),
            None,
            "unknown work has no percentage"
        );
        t.platform().set_motion(MotionOverride::Full);
        t.pump();
        let resumed = bars(&mut t);
        t.pump_for(ms(200));
        assert_ne!(bars(&mut t), resumed, "Full resumes visible motion");
        t.replace_root(SizedBox::shrink());
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "an unmounted indicator runs nothing"
        );
        t.finish();
    }
}

/// The disabled ticker mode runs on the scenario tester. The detached scope stays on the widget
/// harness: its subject is an indicator under a detached `AnimationRegistryScope`, and the scenario
/// tester's window installs its own frame clock, which a test does not wrap.
mod initially_inactive_loading_stays_visible_without_a_percentage {
    use super::*;

    #[test]
    fn disabled_mode() {
        let tree = |enabled: bool| {
            TickerMode::new(Theme::new(
                ThemeData::light(),
                LinearProgressIndicator::new(),
            ))
            .enabled(enabled)
        };
        let mut t = Tester::mount_in(tree(false), window());
        t.platform().set_motion(MotionOverride::Full);
        t.pump();
        let stopped = bars(&mut t);
        assert!(
            !stopped.is_empty(),
            "initially inactive loading needs visible busy feedback"
        );
        assert_eq!(stopped, [(90.0, 150.0)]);
        t.pump_for(ms(500));
        assert_eq!(bars(&mut t), stopped);
        assert_eq!(announced(&mut t, "Loading"), None);
        t.replace_root(tree(true));
        t.pump();
        let resumed = bars(&mut t);
        t.pump_for(ms(200));
        assert_ne!(
            bars(&mut t),
            resumed,
            "binding or enabling the retained indicator restores motion"
        );
        t.replace_root(SizedBox::shrink());
        assert!(
            !t.freeze_at(Duration::ZERO).ticking(),
            "an unmounted indicator runs nothing"
        );
        t.finish();
    }

    #[test]
    fn detached_scope() {
        let indicator = || {
            TickerMode::new(Theme::new(
                ThemeData::light(),
                LinearProgressIndicator::new(),
            ))
        };
        let mut t = Tester::mount_in(AnimationRegistryScope::detached(indicator()), window());
        t.platform().set_motion(MotionOverride::Full);
        t.pump();
        let stopped = bars(&mut t);
        assert_eq!(
            stopped,
            [(90.0, 150.0)],
            "initially inactive loading needs visible busy feedback"
        );
        t.pump_for(ms(500));
        assert_eq!(bars(&mut t), stopped);
        assert_eq!(announced(&mut t, "Loading"), None);
        let driver = AnimationRegistryDriver::new();
        let tick = |t: &mut Tester, at: Duration| {
            driver.tick_all(&MotionClock::new().frame(at));
            t.pump();
        };
        t.replace_root(AnimationRegistryScope::new(
            driver.animation_registry().clone(),
            indicator(),
        ));
        tick(&mut t, Duration::ZERO);
        let resumed = bars(&mut t);
        tick(&mut t, ms(200));
        assert_ne!(
            bars(&mut t),
            resumed,
            "binding or enabling the retained indicator restores motion"
        );
        t.replace_root(AnimationRegistryScope::new(
            driver.animation_registry().clone(),
            SizedBox::shrink(),
        ));
        assert!(driver.animation_registry().is_empty());
        t.finish();
    }
}

/// A disabled ancestor ticker mode holds the indicator still whatever its own mode says, the
/// motion policy and the ancestor's resumption each keep it still while the other holds, and a
/// live pause replaces the moving painter at once. The window's frame registry is the one the
/// indicator ticks with throughout: a registry swapped under the pause is not something a test
/// of the window can make.
#[test]
fn nested_pause_and_policy_changes_retain_visible_loading() {
    let tree = |enabled: bool| {
        TickerMode::new(TickerMode::new(Theme::new(
            ThemeData::light(),
            LinearProgressIndicator::new(),
        )))
        .enabled(enabled)
    };
    let mut t = Tester::mount_in(tree(false), window());
    t.platform().set_motion(MotionOverride::Full);
    t.pump();
    let stopped = bars(&mut t);
    assert!(
        !stopped.is_empty(),
        "enabled child cannot override a disabled ancestor"
    );
    assert_eq!(stopped, [(90.0, 150.0)]);
    t.pump_for(ms(500));
    assert_eq!(bars(&mut t), stopped);
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump_for(ms(350));
    assert_eq!(bars(&mut t), stopped);
    t.replace_root(tree(false));
    t.replace_root(tree(true));
    t.pump_for(ms(350));
    assert_eq!(
        bars(&mut t),
        stopped,
        "resuming the configured mode does not override Reduce"
    );
    assert!(!t.freeze_at(Duration::ZERO).ticking());
    t.platform().set_motion(MotionOverride::Full);
    t.pump();
    let resumed = bars(&mut t);
    t.pump_for(ms(200));
    assert_ne!(bars(&mut t), resumed);
    t.replace_root(tree(false));
    assert_eq!(
        bars(&mut t),
        stopped,
        "live pause replaces the animated painter immediately"
    );
    t.replace_root(SizedBox::shrink());
    assert!(!t.freeze_at(Duration::ZERO).ticking());
    t.finish();
}

mod reduced_motion_determinate_switches_keep_their_meaning {
    use super::*;

    #[test]
    fn ltr() {
        switch_case(TextDirection::Ltr);
    }

    #[test]
    fn rtl() {
        switch_case(TextDirection::Rtl);
    }

    fn switch_case(direction: TextDirection) {
        let mut t = mount_bar(direction, LinearProgressIndicator::new());
        t.platform().set_motion(MotionOverride::Reduce);
        t.pump();
        let unknown = bars(&mut t);
        assert_eq!(unknown, [(90.0, 150.0)]);
        t.replace_root(view(
            direction,
            LinearProgressIndicator::new().value(Some(0.25)),
        ));
        let expected = if direction == TextDirection::Ltr {
            (0.0, 60.0)
        } else {
            (180.0, 240.0)
        };
        assert_eq!(bars(&mut t), [expected]);
        assert!(!t.freeze_at(Duration::ZERO).ticking());
        assert_eq!(announced(&mut t, "Loading").as_deref(), Some("25%"));
        t.replace_root(view(direction, LinearProgressIndicator::new()));
        t.pump_for(ms(500));
        assert_eq!(bars(&mut t), unknown);
        assert!(!t.freeze_at(Duration::ZERO).ticking());
        assert_eq!(announced(&mut t, "Loading"), None);
        t.finish();
    }
}
