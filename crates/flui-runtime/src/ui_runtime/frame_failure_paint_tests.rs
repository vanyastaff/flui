//! A render object whose paint panics is contained in its frame and reported once per streak
//! as a `PaintPanic`, drained after the whole attempt (ADR-0478 §5).

use flui_rendering::layout::Mounted;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_widgets::SizedBox;

use super::{FrameFailureHandler, FrameFailureKind, SegmentPhase, UiRuntime};
use crate::frame_failure::{FailureDisposition, FrameFailureDetail, PaintPanicSite, PanicText};
use crate::testing::ScriptedSink;

const PANIC_TEXT: &str = "PanicsInPaint::paint -- intentional test panic";

/// The line [`fail_paint`]'s panic is raised at.
const PAINT_PANIC_LINE: u32 = line!() + 3;

fn fail_paint() {
    panic!("{PANIC_TEXT}");
}

/// A leaf that fills its constraints and whose paint always panics.
struct PanicsInPaint;

impl flui_foundation::inspect::Inspect for PanicsInPaint {
    fn kind(&self) -> &'static str {
        "PanicsInPaint"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PanicsInPaint {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx.constraints().biggest())
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {
        fail_paint();
    }
}

/// What a handler saw of one report.
#[derive(Debug, PartialEq)]
enum Seen {
    Paint {
        render_object: &'static str,
        site: PaintPanicSite,
        message: PanicText,
        disposition: FailureDisposition,
        consecutive: u32,
    },
    Segment(SegmentPhase),
    Other(String),
}

/// A runtime whose pipeline root paints a panic, with a handler that keeps what it sees.
fn mount(detail: FrameFailureDetail) -> (UiRuntime, Rc<RefCell<Vec<Seen>>>) {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime.set_frame_failure_detail(detail);
    ui_runtime
        .attach_root_widget(&SizedBox::new(10.0, 10.0))
        .expect("root attaches");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        sink.borrow_mut().push(match &report.kind {
            FrameFailureKind::PaintPanic {
                render_object,
                site,
                message,
                ..
            } => Seen::Paint {
                render_object,
                site: *site,
                message: message.clone(),
                disposition: report.disposition,
                consecutive: report.consecutive_failures,
            },
            FrameFailureKind::SegmentPanic { phase, .. } => Seen::Segment(*phase),
            other => Seen::Other(format!("{other:?}")),
        });
    })));
    ui_runtime.pipeline_for_test().with_mut(|owner| {
        let root = owner.insert(Box::new(PanicsInPaint)
            as Box<
                dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::BoxProtocol>,
            >);
        owner.set_root_id(Some(root));
    });
    (ui_runtime, seen)
}

fn quietly<R>(f: impl FnOnce() -> R) -> R {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = catch_unwind(AssertUnwindSafe(f));
    std::panic::set_hook(previous);
    result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
}

/// The frame of a paint panic is presented, and its one report is `Contained`, leaves the
/// streak of dropped frames where it was, and keeps the panic's text under `Verbatim` only.
pub(crate) fn a_paint_panic_report_keeps_its_text_under_verbatim_only() {
    for (detail, message) in [
        (
            FrameFailureDetail::Verbatim,
            PanicText::Verbatim(PANIC_TEXT.into()),
        ),
        (FrameFailureDetail::Redacted, PanicText::Redacted),
    ] {
        let (ui_runtime, seen) = mount(detail);
        let mut backend = ScriptedSink::always_presents();
        assert!(
            quietly(|| ui_runtime.render_frame(&mut backend)),
            "{detail:?}: the frame of a contained paint panic is presented"
        );
        assert_eq!(
            *seen.borrow(),
            [Seen::Paint {
                render_object: "PanicsInPaint",
                site: PaintPanicSite::Paint,
                message,
                disposition: FailureDisposition::Contained,
                consecutive: 0,
            }],
            "{detail:?}"
        );
    }
}

/// A Scene-segment panic in the frame of a contained paint panic drops that frame, and the paint
/// report, drained after the whole attempt, is delivered once before it. The retry paints the
/// node again, since the runtime marks the root for it, and the repeated panic of the same streak
/// reports nothing.
pub(crate) fn a_paint_panic_is_reported_when_the_frame_unwinds_after_paint() {
    let (ui_runtime, seen) = mount(FrameFailureDetail::Verbatim);
    let armed = Rc::new(std::cell::Cell::new(true));
    let probe = Rc::clone(&armed);
    ui_runtime.presentations.primary().set_segment_probe(
        SegmentPhase::Scene,
        Some(Box::new(move |_| {
            assert!(
                !probe.replace(false),
                "scene probe -- intentional one-shot panic"
            );
        })),
    );
    let mut backend = ScriptedSink::always_presents();
    assert!(
        !quietly(|| ui_runtime.render_frame(&mut backend)),
        "the Scene panic drops the frame"
    );
    assert_eq!(
        *seen.borrow(),
        [
            Seen::Paint {
                render_object: "PanicsInPaint",
                site: PaintPanicSite::Paint,
                message: PanicText::Verbatim(PANIC_TEXT.into()),
                disposition: FailureDisposition::Contained,
                consecutive: 0,
            },
            Seen::Segment(SegmentPhase::Scene),
        ],
    );

    assert!(
        ui_runtime.wait_out_failure_retry_for_test(),
        "the dropped frame arms its retry"
    );
    assert!(
        quietly(|| ui_runtime.render_frame(&mut backend)),
        "the retry presents"
    );
    assert_eq!(
        seen.borrow().len(),
        2,
        "the retry reports no second paint panic: {:?}",
        seen.borrow()
    );
}

/// A 1 by 1 leaf whose paint always panics.
#[derive(Debug)]
struct TinyPanics;

impl flui_foundation::inspect::Inspect for TinyPanics {
    fn kind(&self) -> &'static str {
        "TinyPanics"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for TinyPanics {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx
            .constraints()
            .constrain(flui_foundation::geometry::Size::new(1.0, 1.0)))
    }

    fn paint(&self, _ctx: &mut flui_rendering::context::PaintContext<'_, Self::Arity>) {
        fail_paint();
    }
}

/// A frame in which more render objects panic than a take returns reports the first
/// `PAINT_PANIC_REPORT_BOUND`, the last of them carrying the count of the rest and none of the
/// others carrying one.
pub(crate) fn a_frame_past_the_report_bound_counts_the_rest_on_its_last_report() {
    use flui_rendering::pipeline::PAINT_PANIC_REPORT_BOUND;
    let panicking = 20_u32;
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(10.0, 10.0))
        .expect("root attaches");
    let unreported = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&unreported);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        if let FrameFailureKind::PaintPanic { unreported, .. } = &report.kind {
            sink.borrow_mut().push(*unreported);
        }
    })));
    ui_runtime.pipeline_for_test().with_mut(|owner| {
        let mut column =
            flui_rendering::testing::box_node(Mounted::new(flui_objects::RenderFlex::column()));
        for _ in 0..panicking {
            column = column.child(flui_rendering::testing::box_node(TinyPanics));
        }
        let (root, _) = flui_rendering::testing::tree::mount(owner, column);
        owner.set_root_id(Some(root));
    });
    let mut backend = ScriptedSink::always_presents();
    assert!(quietly(|| ui_runtime.render_frame(&mut backend)));
    let mut expected = vec![0; PAINT_PANIC_REPORT_BOUND];
    *expected.last_mut().expect("the bound is not zero") =
        panicking - u32::try_from(PAINT_PANIC_REPORT_BOUND).expect("a small bound");
    assert_eq!(*unreported.borrow(), expected);
}

/// A paint panic's report names the line the paint panicked at under `Verbatim`, in a debug
/// build whose process records where panics are raised, and no line under `Redacted` (ADR-0537).
///
/// A test of its own, outside `frame_failure_containment_matrix`: the matrix runs its cases in one
/// process, and a case there that restores an older panic hook ends the recording for every later
/// one (ADR-0537, "Known limits").
#[test]
fn a_paint_panic_report_names_its_line_under_verbatim_only() {
    flui_foundation::panic::location::install_hook();
    for detail in [FrameFailureDetail::Verbatim, FrameFailureDetail::Redacted] {
        let (ui_runtime, _) = mount(detail);
        let located = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&located);
        ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
            if let FrameFailureKind::PaintPanic { panic_location, .. } = &report.kind {
                sink.borrow_mut().push(
                    panic_location
                        .as_ref()
                        .map(|at| (at.file().to_owned(), at.line())),
                );
            }
        })));
        let mut backend = ScriptedSink::always_presents();
        assert!(
            ui_runtime.render_frame(&mut backend),
            "{detail:?}: the frame of a contained paint panic is presented"
        );
        let expected = (cfg!(debug_assertions) && detail == FrameFailureDetail::Verbatim)
            .then(|| (file!().to_owned(), PAINT_PANIC_LINE));
        assert_eq!(*located.borrow(), [expected], "{detail:?}");
    }
}
