//! A render object whose paint panics, as a test sees it (ADR-0478 §5): the frame is presented
//! with the object's box filled, and the test fails at its next pump, verb or end unless it takes
//! the report with `take_paint_panics`, on the headless host and the scenario tester alike.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_foundation::panic::payload_text;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::{Tester, find, matcher};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::{CustomPaint, Row, Text};

/// Panics every time it is asked to paint.
#[derive(Debug)]
struct PanickingPainter;

impl CustomPainter for PanickingPainter {
    fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {
        panic!("the painter panics");
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
}

/// A 20 by 20 box drawn by [`PanickingPainter`], beside the number a test sets.
#[derive(Clone, StatefulView)]
struct Beside {
    number: SharedSignal<u32>,
}

struct BesideState {
    number: Signal<u32>,
}

impl StatefulView for Beside {
    type State = BesideState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        BesideState {
            number: self.number.bind(ctx),
        }
    }
}

impl ViewState<Beside> for BesideState {
    fn build(&self, _view: &Beside, ctx: &dyn BuildContext) -> impl IntoView {
        Row::new((
            CustomPaint::new()
                .painter(PanickingPainter)
                .size(Size::new(20.0, 20.0)),
            Text::new(self.number.get(ctx).to_string()),
        ))
    }
}

fn raised_text(caught: std::thread::Result<()>) -> String {
    let payload = caught.expect_err("the paint panic the test did not take is raised");
    payload_text(&*payload).unwrap_or_default().to_owned()
}

/// The frame of a paint panic is presented and its report kept: the host's next pump raises it
/// unless the test took it, and a taken report is not raised; the scenario tester raises it at
/// its next verb or its end the same way. One row per host and per whether the test takes it.
///
/// Fails against a host that raises only dropped frames: the test passes with a hole in its
/// frame.
#[test]
fn a_paint_panic_fails_the_test_unless_taken() {
    for takes in [false, true] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(100, 40));
        host.attach(&Beside {
            number: SharedSignal::new(0),
        })
        .expect("a fresh host has no root yet");
        let first = host.pump(Duration::ZERO);
        assert!(
            first.presented(),
            "host, takes {takes}: the frame of a paint panic is presented"
        );
        if takes {
            let taken = host.take_paint_panics();
            let [panic] = taken.as_slice() else {
                panic!("host: one report, got {taken:?}");
            };
            assert_eq!(panic.render_object, "RenderCustomPaint");
            assert_eq!(panic.message, "the painter panics");
            let _ = host.pump(Duration::ZERO);
        } else {
            let text = raised_text(catch_unwind(AssertUnwindSafe(|| {
                let _ = host.pump(Duration::ZERO);
            })));
            assert!(
                text.contains("RenderCustomPaint") && text.contains("the painter panics"),
                "host: the raise names the render object and its panic: {text}"
            );
        }
    }

    for takes in [false, true] {
        let caught = catch_unwind(AssertUnwindSafe(|| {
            let mut t = Tester::mount(Beside {
                number: SharedSignal::new(0),
            });
            if takes {
                let taken = t.take_paint_panics();
                assert_eq!(taken.len(), 1, "tester: one report, got {taken:?}");
            }
            t.finish();
        }));
        if takes {
            assert!(caught.is_ok(), "tester: a taken report is not raised");
        } else {
            let text = raised_text(caught);
            assert!(
                text.contains("RenderCustomPaint") && text.contains("the painter panics"),
                "tester: the end raises the report: {text}"
            );
        }
    }
}

/// A painter that panics beside a counter: each frame shows the counter's new number, and the
/// test takes one report for the whole streak, not one per frame.
///
/// Fails against a paint panic that drops its frame (the counter stays at its first number) or
/// one reported on every frame it is painted again.
#[test]
fn a_counter_beside_a_panicking_painter_keeps_updating() {
    let number = SharedSignal::new(0);
    let mut t = Tester::mount(Beside {
        number: number.clone(),
    });
    let taken = t.take_paint_panics();
    assert_eq!(
        taken.len(),
        1,
        "the mount's frame reports the panic: {taken:?}"
    );
    for shown in 1..=3_u32 {
        number.set(shown);
        t.pump();
        t.expect(&find::text(shown.to_string()), matcher::exists());
    }
    assert_eq!(
        t.take_paint_panics(),
        Vec::new(),
        "a node that keeps panicking reports once per streak"
    );
    t.finish();
}

/// Each verb of the scenario tester raises a paint panic an earlier frame reported and the test
/// did not take, before it acts: one row per verb that runs a frame or asks the window.
///
/// Fails against a verb that acts over a hole the test never took.
#[test]
fn every_tester_verb_raises_an_untaken_paint_panic() {
    type Verb = fn(&mut Tester);
    let rows: [(&str, Verb); 6] = [
        ("pump", |t| t.pump()),
        ("settle", |t| {
            let _ = t.settle();
        }),
        ("snapshot", |t| {
            let _ = t.snapshot();
        }),
        ("perform", |t| {
            t.perform(&flui_testing::scenario::gesture::tap_at(
                flui_protocol::geometry::LogicalPoint::new(90.0, 10.0),
            ));
        }),
        ("replace_root", |t| t.replace_root(Text::new("replaced"))),
        ("resize", |t| {
            t.resize(120, 40, std::num::NonZeroU32::new(1).expect("one frame"));
        }),
    ];
    for (row, verb) in rows {
        let mut t = Tester::mount(Beside {
            number: SharedSignal::new(0),
        });
        let text = raised_text(catch_unwind(AssertUnwindSafe(|| verb(&mut t))));
        assert!(
            text.contains("RenderCustomPaint") && text.contains("the painter panics"),
            "{row}: the verb raises the report: {text}"
        );
        t.finish_unchecked("the row ended at its raise");
    }
}

/// Twenty painters that panic in one frame: a take returns `PAINT_PANIC_REPORT_BOUND` reports,
/// and a raise of the untaken ones names the first and counts the other nineteen.
///
/// Fails against a host that keeps every report of a frame, or one whose raise counts only the
/// reports it kept.
#[test]
fn a_frame_past_the_report_bound_keeps_sixteen_and_counts_the_rest() {
    use flui_rendering::pipeline::PAINT_PANIC_REPORT_BOUND;
    let painters = || {
        flui_widgets::Column::new(
            (0..20)
                .map(|_| {
                    CustomPaint::new()
                        .painter(PanickingPainter)
                        .size(Size::new(1.0, 1.0))
                        .boxed()
                })
                .collect::<Vec<_>>(),
        )
    };
    for takes in [true, false] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(100, 40));
        host.attach(&painters())
            .expect("a fresh host has no root yet");
        let _ = host.pump(Duration::ZERO);
        if takes {
            assert_eq!(host.take_paint_panics().len(), PAINT_PANIC_REPORT_BOUND);
            let _ = host.pump(Duration::ZERO);
        } else {
            let text = raised_text(catch_unwind(AssertUnwindSafe(|| {
                let _ = host.pump(Duration::ZERO);
            })));
            assert!(
                text.contains("(and 19 more render objects"),
                "the raise counts every other report: {text}"
            );
        }
    }
}
