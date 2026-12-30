//! The progress indicators beyond the linear bars' timing: the gap and stop, the circular
//! and wavy variants, the shared value policy, reduced motion, and the Material refresh
//! indicator, read from recorded frames and the semantics tree.
//!
//! The tests on the scenario tester read the window's frame registry through the causes it
//! names: a ticker that runs keeps the window busy, and a controller registered but stopped asks
//! for no frame, so it is not what they see. One test and one part of another stay on the widget
//! harness, each naming the read the scenario tester lacks.

use std::f64::consts::{FRAC_PI_2, TAU};
use std::time::Duration;

use flui_material::{
    CircularProgressIndicator, CircularWavyProgressIndicator, ContainedLoadingIndicator,
    LinearProgressIndicator, LinearWavyProgressIndicator, LoadingIndicator, MaterialApp,
    MaterialStyle, Theme, ThemeData,
};
use flui_painting::DrawCommandBuf;
use flui_painting::paint::PathCommand;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role as WireRole;
use flui_sdk::animation::{MotionOverride, Vsync};
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{Point, Size};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Alternative, Column, ControlSpec, Directionality, GestureAlternatives, RefreshController,
    RefreshIndicator, RefreshIntent, ScrollController, ScrollView, SingleChildScrollView, SizedBox,
};
use flui_testing::a11y::Role;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

use crate::common::{LaidOut, lay_out_animated, tight};

const WIDTH: f64 = 240.0;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{what}: {actual}, expected {expected}"
    );
}

/// The light theme's active and track colors.
fn colors() -> (Color, Color) {
    let scheme = ThemeData::light().color_scheme;
    (scheme.primary, scheme.secondary_container)
}

fn themed(view: impl View, direction: TextDirection) -> impl View {
    Directionality::new(direction, Theme::new(ThemeData::light(), view))
}

/// `view` mounted alone in a window of `width` × `height`; a run the mount starts is anchored
/// on the mount's frame.
fn mount(view: impl View, width: f64, height: f64, direction: TextDirection) -> Tester {
    Tester::mount_in(
        themed(view, direction),
        TestWindow::new(WindowSpec::new(width as u32, height as u32)),
    )
}

/// `view` laid out alone at `width` × `height` on the widget harness under a ticking scope,
/// its first frame anchored at virtual time zero.
fn lay_out_alone(
    view: impl View,
    width: f64,
    height: f64,
    direction: TextDirection,
) -> (LaidOut, Vsync) {
    let vsync = Vsync::new();
    let mut laid = lay_out_animated(
        VsyncScope::new(vsync.clone(), themed(view, direction)),
        tight(width, height),
        vsync.clone(),
    );
    laid.pump_for(Duration::ZERO);
    (laid, vsync)
}

/// What the last frame drew.
fn drawn(t: &mut Tester) -> Vec<DrawCommandBuf> {
    let shown = t.frame().shown_commands();
    shown.into_iter().map(|shown| shown.command).collect()
}

fn bars(ops: &[DrawCommandBuf], color: Color) -> Vec<(f64, f64)> {
    ops.iter()
        .filter_map(|command| match &command.op {
            DrawOp::RRect { rrect, paint } if paint.color == color => {
                let bar = command.payload(*rrect).rect;
                Some((bar.left(), bar.right()))
            }
            _ => None,
        })
        .collect()
}

fn circles(ops: &[DrawCommandBuf], color: Color) -> Vec<(f64, f64, f64)> {
    ops.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Circle {
                center,
                radius,
                paint,
            } if paint.color == color => Some((center.x, center.y, *radius)),
            _ => None,
        })
        .collect()
}

fn arcs(ops: &[DrawCommandBuf], color: Color) -> Vec<(f64, f64)> {
    ops.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Arc {
                start_angle,
                sweep_angle,
                paint,
                ..
            } if paint.color == color => Some((*start_angle, *sweep_angle)),
            _ => None,
        })
        .collect()
}

/// The points of every polyline path painted in `color`.
fn paths(ops: &[DrawCommandBuf], color: Color) -> Vec<Vec<Point<f64>>> {
    ops.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Path { path, paint } if paint.color == color => Some(
                command
                    .payload(*path)
                    .commands()
                    .filter_map(|command| match command {
                        PathCommand::MoveTo(p) | PathCommand::LineTo(p) => Some(p),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// The value assistive technology reads for the one progress bar, which carries the default
/// label "Loading".
fn announced(t: &mut Tester) -> Option<String> {
    let node = t.read(&find::role(WireRole::ProgressIndicator));
    assert_eq!(node.name.as_deref(), Some("Loading"), "the default label");
    node.value
}

/// As [`announced`], on the widget harness.
fn announced_on(laid: &mut LaidOut) -> Option<String> {
    laid.enable_semantics();
    laid.tick();
    let tree = laid.a11y_tree().expect("semantics enabled");
    let node = tree.find_by_label("Loading").expect("the default label");
    assert_eq!(node.role(), Role::ProgressIndicator);
    node.value().map(str::to_owned)
}

/// How far a 240 × 10 linear wave strays from its centre line.
fn linear_swing(ops: &[DrawCommandBuf], primary: Color) -> f64 {
    paths(ops, primary)
        .iter()
        .flatten()
        .map(|p| (p.y - 5.0).abs())
        .fold(0.0, f64::max)
}

/// How far a 48 dp circular wave strays from its 20.4 dp circle.
fn circular_swing(ops: &[DrawCommandBuf], primary: Color) -> f64 {
    paths(ops, primary)
        .iter()
        .flatten()
        .map(|p| ((p.x - 24.0).hypot(p.y - 24.0) - 20.4).abs())
        .fold(0.0, f64::max)
}

/// An indeterminate indicator runs for as long as it is mounted, so the end does not wait for
/// it to settle.
const RUNS: &str = "an indeterminate indicator runs for as long as it is mounted";

/// A refresh whose future never completes keeps its indicator running for as long as it is
/// mounted.
const REFRESHING: &str = "the refresh never completes, so its indicator runs while mounted";

/// Ends a row whose wave swings by `swing`: a wave that swings travels for as long as it is
/// mounted, and a flat one runs nothing, so the end waits for it to settle.
fn end_row(t: Tester, swing: f64) {
    if swing > 0.0 {
        t.finish_unchecked("a visible wave travels for as long as it is mounted");
    } else {
        t.finish();
    }
}

/// The touch contact of the tests.
fn finger() -> HeldPointer {
    HeldPointer::touch()
}

/// Horizontal spans, `(left, right)` in pixels.
type Spans = &'static [(f64, f64)];
/// Stop dots, `(x, y, radius)` in pixels.
type Dots = &'static [(f64, f64, f64)];

/// A determinate linear indicator: the active bar, a 4 dp gap, the track, and the 4 dp stop
/// dot at the track's end, mirrored in RTL; no stop once the bar reaches it; the still
/// indeterminate segment keeps its gaps and has no stop.
pub fn linear_gap_and_stop() {
    let (primary, track) = colors();
    let rows: [(f64, TextDirection, Spans, Spans, Dots); 5] = [
        (
            0.25,
            TextDirection::Ltr,
            &[(0.0, 60.0)],
            &[(64.0, 240.0)],
            &[(238.0, 2.0, 2.0)],
        ),
        (
            0.25,
            TextDirection::Rtl,
            &[(180.0, 240.0)],
            &[(0.0, 176.0)],
            &[(2.0, 2.0, 2.0)],
        ),
        (
            0.0,
            TextDirection::Ltr,
            &[],
            &[(0.0, 240.0)],
            &[(238.0, 2.0, 2.0)],
        ),
        (1.0, TextDirection::Ltr, &[(0.0, 240.0)], &[], &[]),
        (0.99, TextDirection::Ltr, &[(0.0, 237.6)], &[], &[]),
    ];
    let same = |painted: &[(f64, f64)], expected: Spans, what: &str| {
        assert_eq!(painted.len(), expected.len(), "{what}: {painted:?}");
        for (piece, want) in painted.iter().zip(expected) {
            close(piece.0, want.0, what);
            close(piece.1, want.1, what);
        }
    };
    for (value, direction, active, pieces, stop) in rows {
        let mut t = mount(
            LinearProgressIndicator::new().value(Some(value)),
            WIDTH,
            4.0,
            direction,
        );
        let what = format!("{value} {direction:?}");
        same(
            &bars(&drawn(&mut t), primary),
            active,
            &format!("{what} active"),
        );
        same(
            &bars(&drawn(&mut t), track),
            pieces,
            &format!("{what} track"),
        );
        assert_eq!(circles(&drawn(&mut t), primary), stop, "{what} stop");
        t.finish();
    }

    let mut t = mount(
        LinearProgressIndicator::new(),
        WIDTH,
        4.0,
        TextDirection::Ltr,
    );
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    assert_eq!(bars(&drawn(&mut t), primary), [(90.0, 150.0)]);
    assert_eq!(bars(&drawn(&mut t), track), [(0.0, 86.0), (154.0, 240.0)]);
    assert!(
        circles(&drawn(&mut t), primary).is_empty(),
        "unknown work has no end to mark"
    );
}

/// A linear indicator states how far it draws, the stop dot of one lower than the dot included
/// (a build with debug assertions refuses a bound it leaves), so one out of view is measured
/// without a canvas.
///
/// Fails against a bound of the indicator's box, and against a painter that states none.
pub fn linear_states_its_bound() {
    let (primary, _) = colors();
    let bar = |value: f64| LinearProgressIndicator::new().value(Some(value));
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let mut t = mount(bar(0.25), WIDTH, 2.0, direction);
        let across = if direction == TextDirection::Ltr {
            238.0
        } else {
            2.0
        };
        assert_eq!(circles(&drawn(&mut t), primary), [(across, 1.0, 2.0)]);
        t.finish();
    }
    // One of no width draws nothing, its stop included, and any other draws its bar.
    for (width, draws) in [(0.0, false), (0.5, true)] {
        let narrow = Constrain::tight(Size::new(width, 4.0)).child(bar(0.25));
        let mut t = mount(narrow, WIDTH, 4.0, TextDirection::Ltr);
        assert_eq!(!drawn(&mut t).is_empty(), draws, "{width} px wide");
        t.finish();
    }

    let page = |value: f64| {
        let below = Column::new(vec![
            SizedBox::new(WIDTH, 400.0).boxed(),
            bar(value).boxed(),
        ]);
        themed(
            SingleChildScrollView::new().child(below),
            TextDirection::Ltr,
        )
    };
    let mut t = Tester::mount_in(page(0.25), TestWindow::new(WindowSpec::new(240, 100)));
    let window = t.measure(|t| t.replace_root(page(0.5)));
    let work = window.report().expect("the window stands").pipeline;
    assert!(work.nodes_measured > 0, "{work:?}");
    assert_eq!(work.canvases_measured, 0, "{work:?}");
    t.finish();
}

/// A determinate circular indicator: the active arc clockwise from 12 o'clock and the track
/// round the rest, a gap of 4 dp plus a stroke (for the round caps) at each end, on the 18 dp
/// circle through the stroke's centre; under reduced motion a new value shows at once.
///
/// Stays on the widget harness: it reads the node's numeric value and its maximum
/// (`numeric_value`, `max_numeric_value`), and the scenario tester's node carries the value as
/// its announced text alone.
pub fn circular_determinate_arcs() {
    let (primary, track) = colors();
    let gap = 8.0 / 18.0;
    let (mut laid, vsync) = lay_out_alone(
        CircularProgressIndicator::new().value(Some(0.25)),
        40.0,
        40.0,
        TextDirection::Ltr,
    );
    let active = arcs(&laid.draw_ops(), primary);
    assert_eq!(active.len(), 1, "{active:?}");
    close(active[0].0, -FRAC_PI_2, "active start");
    close(active[0].1, FRAC_PI_2, "active sweep");
    let rest = arcs(&laid.draw_ops(), track);
    assert_eq!(rest.len(), 1, "{rest:?}");
    close(rest[0].0, gap, "track start");
    close(rest[0].1, TAU - FRAC_PI_2 - 2.0 * gap, "track sweep");
    assert_eq!(announced_on(&mut laid).as_deref(), Some("25%"));
    let tree = laid.a11y_tree().expect("semantics enabled");
    let node = tree.find_by_label("Loading").expect("the default label");
    assert_eq!(node.raw().numeric_value(), Some(25.0), "a 0–100 range");
    assert_eq!(node.raw().max_numeric_value(), Some(100.0));

    laid.set_motion_override(MotionOverride::Reduce);
    laid.pump_widget(VsyncScope::new(
        vsync,
        themed(
            CircularProgressIndicator::new().value(Some(0.6)),
            TextDirection::Ltr,
        ),
    ));
    close(
        arcs(&laid.draw_ops(), primary)[0].1,
        0.6 * TAU,
        "the value jumps",
    );
}

/// Every determinate variant draws a finite arc or bar and announces a finite percentage for
/// any value: clamped into [0, 1], a non-finite value keeping the last finite one (0 before
/// the first).
pub fn determinate_values_stay_finite() {
    let (primary, _) = colors();
    let sweep_of = |ops: &[DrawCommandBuf]| arcs(ops, primary).iter().map(|arc| arc.1).sum::<f64>();
    // A round cap reaches 2 dp past the last point of the 4 dp stroke.
    let wave_end = |ops: &[DrawCommandBuf]| {
        paths(ops, primary)
            .iter()
            .flatten()
            .map(|p| p.x + 2.0)
            .fold(0.0, f64::max)
    };

    // A first value: NaN and ∞ show 0, 1.5 shows all of it.
    for (value, share, percent) in [
        (f64::NAN, 0.0, "0%"),
        (f64::INFINITY, 0.0, "0%"),
        (1.5, 1.0, "100%"),
    ] {
        let mut t = mount(
            CircularProgressIndicator::new().value(Some(value)),
            40.0,
            40.0,
            TextDirection::Ltr,
        );
        close(
            sweep_of(&drawn(&mut t)),
            share * TAU,
            &format!("circular {value}"),
        );
        assert_eq!(
            announced(&mut t).as_deref(),
            Some(percent),
            "circular {value}"
        );
        t.finish();

        let mut t = mount(
            LinearWavyProgressIndicator::new().value(Some(value)),
            WIDTH,
            10.0,
            TextDirection::Ltr,
        );
        close(
            wave_end(&drawn(&mut t)),
            share * WIDTH,
            &format!("linear wavy {value}"),
        );
        assert_eq!(
            announced(&mut t).as_deref(),
            Some(percent),
            "linear wavy {value}"
        );
        t.finish();

        let mut t = mount(
            CircularWavyProgressIndicator::new().value(Some(value)),
            48.0,
            48.0,
            TextDirection::Ltr,
        );
        assert_eq!(
            paths(&drawn(&mut t), primary).is_empty(),
            share == 0.0,
            "circular wavy {value}"
        );
        assert_eq!(
            announced(&mut t).as_deref(),
            Some(percent),
            "circular wavy {value}"
        );
        t.finish();
    }

    // A later non-finite value keeps the last finite fraction.
    let mut t = mount(
        CircularProgressIndicator::new().value(Some(0.4)),
        40.0,
        40.0,
        TextDirection::Ltr,
    );
    for value in [f64::INFINITY, f64::NAN, f64::NEG_INFINITY] {
        t.replace_root(themed(
            CircularProgressIndicator::new().value(Some(value)),
            TextDirection::Ltr,
        ));
        close(
            sweep_of(&drawn(&mut t)),
            0.4 * TAU,
            &format!("after 0.4, {value}"),
        );
        assert_eq!(
            announced(&mut t).as_deref(),
            Some("40%"),
            "after 0.4, {value}"
        );
    }
    t.finish();
}

/// An indeterminate circular indicator is the activity arc in the theme's primary color: a
/// progress bar without a value, moving while motion is permitted.
pub fn circular_indeterminate_is_the_activity_arc() {
    let (primary, _) = colors();
    let mut t = mount(
        CircularProgressIndicator::new(),
        40.0,
        40.0,
        TextDirection::Ltr,
    );
    let first = arcs(&drawn(&mut t), primary);
    assert_eq!(first.len(), 1, "{first:?}");
    close(first[0].0, -FRAC_PI_2, "resting start");
    close(first[0].1, 0.1 * TAU, "resting sweep");
    t.pump_for(ms(300));
    assert_ne!(arcs(&drawn(&mut t), primary), first, "the arc moves");
    assert_eq!(announced(&mut t), None);
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "the arc's controller runs"
    );
    t.finish_unchecked(RUNS);
}

/// The wave: 3 dp (linear) and 1.6 dp (circular) at 50 %, flat at 5 % and at 97 %, flat and
/// still under reduced motion, and travelling one wavelength a second.
pub fn waves_rise_lie_flat_and_travel() {
    let (primary, _) = colors();
    for (value, linear, circular) in [(0.5, 3.0, 1.6), (0.05, 0.0, 0.0), (0.97, 0.0, 0.0)] {
        let mut t = mount(
            LinearWavyProgressIndicator::new().value(Some(value)),
            WIDTH,
            10.0,
            TextDirection::Ltr,
        );
        let swing = linear_swing(&drawn(&mut t), primary);
        assert!(
            swing <= linear + 1e-9 && swing >= linear * 0.95,
            "linear {value}: {swing}"
        );
        end_row(t, linear);
        let mut t = mount(
            CircularWavyProgressIndicator::new().value(Some(value)),
            48.0,
            48.0,
            TextDirection::Ltr,
        );
        let swing = circular_swing(&drawn(&mut t), primary);
        assert!(
            swing <= circular + 1e-9 && swing >= circular * 0.95,
            "circular {value}: {swing}"
        );
        end_row(t, circular);
    }

    let mut t = mount(
        LinearWavyProgressIndicator::new().value(Some(0.5)),
        WIDTH,
        10.0,
        TextDirection::Ltr,
    );
    let before = paths(&drawn(&mut t), primary);
    t.pump_for(ms(250));
    let after = paths(&drawn(&mut t), primary);
    assert_ne!(before, after, "the wave travels");
    // A quarter period moves the wave a quarter of its 40 dp wavelength.
    let shifted = |x: f64| 5.0 + 3.0 * (TAU * (x / 40.0 - 0.25)).sin();
    for p in after.iter().flatten() {
        assert!((p.y - shifted(p.x)).abs() < 1e-6, "{p:?}");
    }

    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    assert_eq!(
        linear_swing(&drawn(&mut t), primary),
        0.0,
        "reduced motion lies flat"
    );
    let still = paths(&drawn(&mut t), primary);
    t.pump_for(ms(300));
    assert_eq!(paths(&drawn(&mut t), primary), still, "and still");
    t.finish();

    let mut t = mount(
        CircularWavyProgressIndicator::new(),
        48.0,
        48.0,
        TextDirection::Ltr,
    );
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    let still = paths(&drawn(&mut t), primary);
    assert_eq!(still.len(), 1, "an indeterminate wavy arc stays visible");
    assert!(circular_swing(&drawn(&mut t), primary) < 1e-9, "flat");
    t.pump_for(ms(300));
    assert_eq!(
        paths(&drawn(&mut t), primary),
        still,
        "a still frame under reduced motion"
    );
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a parked indicator needs no continuation"
    );
    assert_eq!(announced(&mut t), None);
    t.finish();
}

/// The bar of an indeterminate wave stays on the wave while it is too short for one: it grows
/// and shrinks without a step to the middle of the track.
///
/// Red-check:
/// ```diff
/// src/progress_indicator/wavy.rs
/// -                let top = wave(f64::midpoint(from, to)) - STROKE / 2.0;
/// +                let top = (height - STROKE) / 2.0;
/// ```
pub fn a_short_bar_lies_on_its_wave() {
    let (primary, _) = colors();
    let mut t = mount(
        LinearWavyProgressIndicator::new(),
        WIDTH,
        10.0,
        TextDirection::Ltr,
    );
    let mut last: Option<f64> = None;
    let (mut short, mut long) = (0, 0);
    for _ in 0..500 {
        t.pump_for(ms(4));
        let ops = drawn(&mut t);
        let bar = ops.iter().find_map(|command| match &command.op {
            DrawOp::RRect { rrect, paint } if paint.color == primary => {
                Some(command.payload(*rrect).rect.center().y)
            }
            _ => None,
        });
        // The one bar in sight: its middle, however it is drawn.
        let waves = paths(&ops, primary);
        let middle = match (bar, waves.as_slice()) {
            (Some(y), []) => {
                short += 1;
                Some(y)
            }
            (None, [points]) if points[points.len() - 1].x - points[0].x < 3.0 => {
                long += 1;
                Some(f64::midpoint(points[0].y, points[points.len() - 1].y))
            }
            _ => None,
        };
        if let (Some(last), Some(middle)) = (last, middle) {
            assert!((last - middle).abs() < 0.8, "from {last} to {middle}");
        }
        last = middle;
    }
    assert!(short > 0 && long > 0, "{short} short, {long} long");
    t.finish_unchecked(RUNS);
}

/// Leaving the flat band eases the amplitude in over 500 ms.
pub fn wave_amplitude_eases_in() {
    let (primary, _) = colors();
    let mut t = mount(
        LinearWavyProgressIndicator::new().value(Some(0.05)),
        WIDTH,
        10.0,
        TextDirection::Ltr,
    );
    assert_eq!(linear_swing(&drawn(&mut t), primary), 0.0);
    t.replace_root(themed(
        LinearWavyProgressIndicator::new().value(Some(0.5)),
        TextDirection::Ltr,
    ));
    // The run's first tick, on the frame after the change, anchors it there.
    t.pump();
    t.pump_for(ms(250));
    let halfway = linear_swing(&drawn(&mut t), primary);
    assert!(halfway > 0.3 && halfway < 2.7, "halfway: {halfway}");
    t.pump_for(ms(300));
    let full = linear_swing(&drawn(&mut t), primary);
    assert!(full > 2.9 && full <= 3.0 + 1e-9, "after 550 ms: {full}");
    t.finish_unchecked("a visible wave travels for as long as it is mounted");
}

/// Under `MaterialApp` a `RefreshIndicator` shows a determinate circular indicator filling
/// with the pull, then an indeterminate one in the theme's primary color while refreshing.
pub fn material_app_refresh_shows_the_circular_indicator() {
    let (primary, track) = colors();
    let refresh = RefreshController::new();
    let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
        RefreshIntent::command("Refresh"),
        SizedBox::new(24.0, 24.0),
    )))
    .expect("one labelled command");
    let mut t = Tester::mount_in(
        MaterialApp::new(
            RefreshIndicator::new(
                alternatives,
                SingleChildScrollView::new()
                    .controller(ScrollController::new())
                    .child(SizedBox::new(300.0, 5000.0)),
            )
            .controller(refresh.clone())
            .on_refresh(|_ctx| std::future::pending::<()>()),
        )
        .theme(ThemeData::light()),
        TestWindow::new(WindowSpec::new(300, 300)),
    );
    t.pump();
    assert!(
        arcs(&drawn(&mut t), primary).is_empty(),
        "nothing while idle"
    );

    finger().play(
        &mut t,
        finger()
            .path(LogicalPoint::new(150.0, 40.0))
            .down()
            .move_to(LogicalPoint::new(150.0, 100.0), Duration::ZERO),
    );

    t.pump();
    let pull = refresh.pull_distance_px();
    assert!(pull > 0.0 && pull < 80.0, "a partial pull: {pull}");
    let active = arcs(&drawn(&mut t), primary);
    assert_eq!(active.len(), 1, "the pull fills an arc: {active:?}");
    close(
        active[0].1,
        pull / 80.0 * TAU,
        "the arc is the pull's share",
    );
    assert_eq!(arcs(&drawn(&mut t), track).len(), 1, "with its track");

    finger().play(&mut t, finger().path(LogicalPoint::new(150.0, 200.0)).up());

    t.pump();
    assert!(refresh.is_refreshing());
    t.pump();
    let spinning = arcs(&drawn(&mut t), primary);
    assert_eq!(spinning.len(), 1, "{spinning:?}");
    close(spinning[0].1, 0.1 * TAU, "the indeterminate arc at rest");
    assert!(
        arcs(&drawn(&mut t), track).is_empty(),
        "an indeterminate arc has no track"
    );
    for _ in 0..20 {
        t.pump_for(ms(16));
    }
    assert_ne!(arcs(&drawn(&mut t), primary), spinning, "it spins");
    t.finish_unchecked(REFRESHING);
}

/// A determinate wave that is flat needs no frames: at rest in a flat band nothing runs, a
/// visible wave runs, and easing back into a flat band stops once the amplitude settles.
pub fn flat_waves_need_no_frames() {
    let mut t = mount(
        LinearWavyProgressIndicator::new().value(Some(0.0)),
        WIDTH,
        10.0,
        TextDirection::Ltr,
    );
    t.pump_for(ms(100));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a flat wave at rest requests no frames"
    );
    let rebuild = |t: &mut Tester, value: f64| {
        t.replace_root(themed(
            LinearWavyProgressIndicator::new().value(Some(value)),
            TextDirection::Ltr,
        ));
        t.pump();
    };
    rebuild(&mut t, 0.5);
    t.pump_for(ms(600));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "a visible wave travels"
    );
    rebuild(&mut t, 0.05);
    t.pump_for(ms(250));
    assert!(
        t.freeze_at(Duration::ZERO).ticking(),
        "the wave keeps travelling while it eases out"
    );
    t.pump_for(ms(300));
    t.pump_for(ms(16));
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a settled flat wave stops"
    );
    assert_eq!(linear_swing(&drawn(&mut t), colors().0), 0.0);
    t.finish();
}

/// Stretched across a huge layout, a wave's path stays finite and bounded in length. Each
/// indicator is laid out at its huge size inside a 48 × 48 window.
pub fn huge_layouts_stay_bounded() {
    let (primary, _) = colors();
    let check = |mut t: Tester, what: &str, reason: &str| {
        let paths = paths(&drawn(&mut t), primary);
        assert!(!paths.is_empty(), "{what}: a wave is drawn");
        for path in &paths {
            assert!(path.len() <= 4097, "{what}: {} points", path.len());
            assert!(
                path.iter().all(|p| p.x.is_finite() && p.y.is_finite()),
                "{what}: a non-finite point"
            );
        }
        t.finish_unchecked(reason);
    };
    let huge = |view: BoxedView, width: f64, height: f64| {
        Tester::mount_in(
            Constrain::tight(Size::new(width, height)).child(themed(view, TextDirection::Ltr)),
            TestWindow::new(WindowSpec::new(48, 48)),
        )
    };
    for side in [1e300, 1e308] {
        check(
            huge(
                CircularWavyProgressIndicator::new()
                    .value(Some(0.5))
                    .boxed(),
                side,
                side,
            ),
            &format!("circular {side}"),
            "a visible wave travels for as long as it is mounted",
        );
        check(
            huge(CircularWavyProgressIndicator::new().boxed(), side, side),
            &format!("circular indeterminate {side}"),
            RUNS,
        );
        check(
            huge(
                LinearWavyProgressIndicator::new().value(Some(0.5)).boxed(),
                side,
                10.0,
            ),
            &format!("linear {side}"),
            "a visible wave travels for as long as it is mounted",
        );
    }
}

/// The outline points of every path painted in `color`, control points left out.
fn outlines(ops: &[DrawCommandBuf], color: Color) -> Vec<Vec<Point<f64>>> {
    ops.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Path { path, paint } if paint.color == color => Some(
                command
                    .payload(*path)
                    .commands()
                    .filter_map(|command| match command {
                        PathCommand::MoveTo(p)
                        | PathCommand::LineTo(p)
                        | PathCommand::QuadraticTo(_, p)
                        | PathCommand::CubicTo(_, _, p) => Some(p),
                        PathCommand::Close => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// The one shape a loading indicator paints in `color`.
fn loading_shape(ops: &[DrawCommandBuf], color: Color) -> Vec<Point<f64>> {
    let mut shapes = outlines(ops, color);
    assert_eq!(shapes.len(), 1, "one shape: {shapes:?}");
    shapes.pop().expect("one shape")
}

/// The area the outline's points enclose: the same for a shape however it is turned.
fn area(points: &[Point<f64>]) -> f64 {
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

/// How far the shape's points reach from the indicator's centre.
fn extent(points: &[Point<f64>]) -> f64 {
    points
        .iter()
        .map(|p| (p.x - 24.0).hypot(p.y - 24.0))
        .fold(0.0, f64::max)
}

/// An indeterminate loading indicator morphs from the soft burst into the nine-sided cookie on
/// a spring: 100 ms in the area is strictly between the two, at 325 ms the spring has
/// overshot past the cookie, the next morph starts from the cookie at 650 ms, and every frame
/// stays inside the 38 dp square.
pub fn loading_indicator_morphs_on_a_spring() {
    let (primary, _) = colors();
    let mut tester = mount(LoadingIndicator::new(), 48.0, 48.0, TextDirection::Ltr);
    let burst = loading_shape(&drawn(&mut tester), primary);
    tester.pump_for(ms(100));
    let early = loading_shape(&drawn(&mut tester), primary);
    tester.pump_for(ms(225));
    let overshoot = loading_shape(&drawn(&mut tester), primary);
    tester.pump_for(ms(325));
    let cookie = loading_shape(&drawn(&mut tester), primary);
    for (shape, what) in [
        (&burst, "burst"),
        (&early, "early"),
        (&overshoot, "overshoot"),
        (&cookie, "cookie"),
    ] {
        assert!(
            extent(shape) <= 19.0 + 1e-9,
            "{what} leaves the 38 dp square: {}",
            extent(shape)
        );
    }
    let (a, e, o, c) = (area(&burst), area(&early), area(&overshoot), area(&cookie));
    assert!(a < c, "the cookie is the larger shape: {a} and {c}");
    assert!(
        e > a && e < c,
        "100 ms into the morph the area is strictly between: {a}, {e}, {c}"
    );
    assert!(
        o > c,
        "the spring overshoots the cookie at 325 ms: {o}, {c}"
    );
    assert!(
        tester.freeze_at(Duration::ZERO).ticking(),
        "the motion runs"
    );
    assert_eq!(announced(&mut tester), None, "busy, without a value");
    tester.finish_unchecked(RUNS);
}

/// Reduced motion and a missing ticking scope show the soft burst standing still,
/// and request no frames.
///
/// The missing ticking scope stays on the widget harness: its subject is an indicator under a
/// frame registry nothing ticks, and the scenario tester's window installs and ticks its own.
pub fn loading_indicator_stands_still() {
    let (primary, _) = colors();
    let mut moving = mount(LoadingIndicator::new(), 48.0, 48.0, TextDirection::Ltr);
    let burst = loading_shape(&drawn(&mut moving), primary);
    moving.finish_unchecked(RUNS);

    let mut t = mount(LoadingIndicator::new(), 48.0, 48.0, TextDirection::Ltr);
    t.pump_for(ms(200));
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump_for(ms(16));
    let still = loading_shape(&drawn(&mut t), primary);
    close(
        area(&still),
        area(&burst),
        "one still shape: the soft burst",
    );
    t.pump_for(ms(500));
    assert_eq!(
        loading_shape(&drawn(&mut t), primary),
        still,
        "it stays still"
    );
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a still indicator requests no frames"
    );
    t.finish();

    let mut unticked = lay_out_animated(
        themed(LoadingIndicator::new(), TextDirection::Ltr),
        tight(48.0, 48.0),
        Vsync::new(),
    );
    unticked.pump_for(ms(300));
    assert_eq!(
        loading_shape(&unticked.draw_ops(), primary),
        burst,
        "without a ticking scope"
    );
}

/// A determinate loading indicator morphs the circle into the soft burst with the value:
/// clamped into [0, 1], a non-finite value keeping the last finite shape (the circle before
/// the first), and the percentage announced.
pub fn loading_indicator_follows_its_value() {
    let (primary, _) = colors();
    let shape = |value: f64| {
        let mut t = mount(
            LoadingIndicator::new().value(Some(value)),
            48.0,
            48.0,
            TextDirection::Ltr,
        );
        let shape = loading_shape(&drawn(&mut t), primary);
        t.finish();
        shape
    };
    let (circle, burst) = (shape(0.0), shape(1.0));
    let half = area(&shape(0.5));
    assert!(
        half > area(&circle).min(area(&burst)) && half < area(&circle).max(area(&burst)),
        "half way is between the circle and the burst"
    );
    assert_eq!(shape(1.5), burst, "clamped to the burst");
    assert_eq!(shape(-2.0), circle, "clamped to the circle");
    assert_eq!(
        shape(f64::NAN),
        circle,
        "the circle before any finite value"
    );

    let mut t = mount(
        LoadingIndicator::new().value(Some(1.0)),
        48.0,
        48.0,
        TextDirection::Ltr,
    );
    assert!(
        !t.freeze_at(Duration::ZERO).ticking(),
        "a determinate indicator needs no frames"
    );
    for value in [f64::NAN, f64::INFINITY] {
        t.replace_root(themed(
            LoadingIndicator::new().value(Some(value)),
            TextDirection::Ltr,
        ));
        assert_eq!(
            loading_shape(&drawn(&mut t), primary),
            burst,
            "{value} keeps the burst"
        );
    }
    assert_eq!(announced(&mut t).as_deref(), Some("100%"));
    t.finish();
}

/// A contained loading indicator paints the 48 dp primary container behind a shape in the
/// on-primary-container color.
pub fn contained_loading_indicator_has_its_container() {
    let scheme = ThemeData::light().color_scheme;
    let mut t = mount(
        ContainedLoadingIndicator::new(),
        48.0,
        48.0,
        TextDirection::Ltr,
    );
    assert_eq!(
        circles(&drawn(&mut t), scheme.primary_container),
        [(24.0, 24.0, 24.0)]
    );
    let shape = loading_shape(&drawn(&mut t), scheme.on_primary_container);
    assert!(extent(&shape) <= 19.0 + 1e-9);
    assert_eq!(
        outlines(&drawn(&mut t), scheme.primary),
        Vec::<Vec<Point<f64>>>::new()
    );
    t.finish_unchecked(RUNS);
}

/// Under a Material 3 Expressive `MaterialApp` a `RefreshIndicator` shows a loading indicator:
/// the circle morphing toward the burst with the pull, then the indeterminate morph.
pub fn expressive_material_app_refresh_shows_the_loading_indicator() {
    let (primary, _) = colors();
    let refresh = RefreshController::new();
    let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
        RefreshIntent::command("Refresh"),
        SizedBox::new(24.0, 24.0),
    )))
    .expect("one labelled command");
    let mut theme = ThemeData::light();
    theme.style = MaterialStyle::Expressive;
    let mut t = Tester::mount_in(
        MaterialApp::new(
            RefreshIndicator::new(
                alternatives,
                SingleChildScrollView::new()
                    .controller(ScrollController::new())
                    .child(SizedBox::new(300.0, 5000.0)),
            )
            .controller(refresh.clone())
            .on_refresh(|_ctx| std::future::pending::<()>()),
        )
        .theme(theme),
        TestWindow::new(WindowSpec::new(300, 300)),
    );
    t.pump();
    assert!(
        outlines(&drawn(&mut t), primary).is_empty(),
        "nothing while idle"
    );

    finger().play(
        &mut t,
        finger()
            .path(LogicalPoint::new(150.0, 40.0))
            .down()
            .move_to(LogicalPoint::new(150.0, 100.0), Duration::ZERO),
    );

    t.pump();
    assert_eq!(
        outlines(&drawn(&mut t), primary).len(),
        1,
        "the pull shows a shape"
    );
    assert!(
        arcs(&drawn(&mut t), primary).is_empty(),
        "not the circular indicator"
    );

    finger().play(&mut t, finger().path(LogicalPoint::new(150.0, 200.0)).up());

    t.pump();
    assert!(refresh.is_refreshing());
    t.pump();
    let first = outlines(&drawn(&mut t), primary);
    assert_eq!(first.len(), 1, "{first:?}");
    for _ in 0..12 {
        t.pump_for(ms(16));
    }
    assert_ne!(outlines(&drawn(&mut t), primary), first, "it morphs");
    t.finish_unchecked(REFRESHING);
}
