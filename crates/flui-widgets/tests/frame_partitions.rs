//! Equal-time acceptance through the mounted runtime, layout and committed scene.

use std::time::Duration;

use crate::motion_tracks::Untold;
use flui_animation::{Linear, SpringDescription};
use flui_foundation::geometry::Size;
use flui_objects::RenderConstrainedBox;
use flui_painting::{DrawOp, styling::Color};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::{AnimatedContainer, AnimatedOpacity, MotionBuilder, SizedBox};

fn tree(opacity: f64, side: f64, spring: bool) -> Constrain {
    let mut geometry = AnimatedContainer::new()
        .child(SizedBox::shrink())
        .width(side)
        .height(side)
        .color(Color::RED)
        .duration(Duration::from_secs(1))
        .curve(Linear);
    if spring {
        geometry = geometry.spring(
            SpringDescription::with_damping_ratio(1.0, 100.0, 0.8).expect("valid geometry spring"),
        );
    }
    let faded = AnimatedOpacity::new(opacity)
        .child(geometry)
        .duration(Duration::from_secs(1))
        .curve(Untold(Linear));
    Constrain::loose(Size::new(200.0, 200.0)).child(faded)
}

/// The opacity, the width and the height of the one rectangle the window shows.
fn sample(t: &mut Tester) -> [f64; 3] {
    let shown = t.frame().shown_commands();
    let rects: Vec<_> = shown
        .iter()
        .filter_map(|shown| match &shown.command.op {
            DrawOp::Rect { rect, paint } => {
                assert_eq!(paint.color, Color::RED);
                Some((shown.opacity, *rect))
            }
            _ => None,
        })
        .collect();
    let [(opacity, bounds)] = rects.as_slice() else {
        panic!("one visible animated rectangle: {rects:?}");
    };
    let laid_out = t.frame().render_all::<Mounted<RenderConstrainedBox>>()[0]
        .size
        .expect("laid out");
    assert_eq!(laid_out, bounds.size(), "paint uses committed layout");
    let sample = [*opacity, bounds.width(), bounds.height()];
    assert!(sample.into_iter().all(f64::is_finite));
    sample
}

/// Moves the clock by `interval` in `steps`, taken in turn; how many frames painted.
fn advance(t: &mut Tester, interval: Duration, steps: &[Duration]) -> u64 {
    let mut remaining = interval;
    let mut painted = 0;
    for step in steps.iter().cycle() {
        if remaining.is_zero() {
            break;
        }
        let step = (*step).min(remaining);
        t.pump_for(step);
        painted += t.frame().report().pipeline.frames_produced;
        remaining -= step;
    }
    painted
}

fn assert_close(actual: [f64; 3], expected: [f64; 3], context: &str) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 1e-8,
            "{context}: actual {actual}, expected {expected}"
        );
    }
}

fn run(steps: &[Duration], spring: bool) -> Vec<([f64; 3], bool)> {
    let mut t = Tester::mount(tree(0.25, 20.0, spring));
    assert_close(sample(&mut t), [0.25, 20.0, 20.0], "initial scene");
    t.replace_root(tree(0.85, 100.0, spring));
    // Both paths observe the same run anchor before any positive-time frame.
    t.pump_for(Duration::ZERO);
    let mut samples = Vec::new();
    let mut previous_ms = 0;
    for checkpoint_ms in [250, 400, 537, 900, 4000] {
        advance(
            &mut t,
            Duration::from_millis(checkpoint_ms - previous_ms),
            steps,
        );
        previous_ms = checkpoint_ms;
        let displayed = sample(&mut t);
        if checkpoint_ms == 250 {
            assert!(displayed[0] > 0.25 && displayed[0] < 0.85);
            assert!(displayed[1] > 20.0, "geometry must advance visibly");
        }
        samples.push((displayed, t.platform().animation_registry().has_running()));
        if checkpoint_ms == 400 {
            t.replace_root(tree(0.4, 60.0, spring));
            t.pump_for(Duration::ZERO);
            assert_close(sample(&mut t), displayed, "equal-time replacement seam");
        }
    }
    assert_close(sample(&mut t), [0.4, 60.0, 60.0], "settled scene");
    assert!(
        !t.platform().animation_registry().has_running(),
        "both motion owners have settled"
    );
    let painted = advance(&mut t, Duration::from_millis(100), steps);
    assert_eq!(painted, 0, "settled frames are idle");
    t.finish();
    samples
}

#[test]
pub(crate) fn mounted_motion_reaches_equal_scenes_across_frame_partitions() {
    // Integer-nanosecond refresh periods plus an exact checkpoint remainder.
    let schedules: [(&str, &[Duration]); 5] = [
        ("30 Hz", &[Duration::from_nanos(33_333_333)]),
        ("60 Hz", &[Duration::from_nanos(16_666_667)]),
        ("120 Hz", &[Duration::from_nanos(8_333_333)]),
        ("144 Hz", &[Duration::from_nanos(6_944_444)]),
        (
            "skipped and repeated frames",
            &[
                Duration::from_millis(7),
                Duration::from_millis(111),
                Duration::ZERO,
                Duration::from_millis(3),
                Duration::from_millis(89),
            ],
        ),
    ];
    for spring in [false, true] {
        // A single advancing frame per checkpoint is an independent partition.
        let reference = run(&[Duration::from_secs(10)], spring);
        for (name, steps) in schedules {
            let actual = run(steps, spring);
            for ((actual, active), (expected, expected_active)) in
                actual.into_iter().zip(&reference)
            {
                assert_close(actual, *expected, name);
                assert_eq!(active, *expected_active, "{name}: settlement at equal time");
            }
        }
    }
}
