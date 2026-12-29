use flui_widgets::SizedBox;

use super::*;
use crate::frame_failure::{FrameFailureHandler, FrameFailureKind, PanicText, SamplingFailure};

/// Failure reports collected through the real registered-handler
/// route — the same `FrameFailureHandler` an embedder registers via
/// `AppConfig::frame_failure_handler`. Flattened to owned
/// fields because `FrameFailureReport` itself is delivered by
/// reference and deliberately not `Clone`.
#[derive(Debug, Clone, PartialEq)]
struct SeenFailure {
    presentation: PresentationId,
    ui_runtime: UiRuntimeId,
    disposition: FailureDisposition,
    consecutive: u32,
    kind: SeenKind,
}

#[derive(Debug, Clone, PartialEq)]
enum SeenKind {
    SamplingPanic {
        first: SamplingFailure,
        blocking: Option<SamplingFailure>,
        admitted_attempt: bool,
        message: PanicText,
        internal_invariant: bool,
    },
    SegmentPanic {
        message: PanicText,
        phase: SegmentPhase,
        internal_invariant: bool,
        panic_location: Option<flui_foundation::panic::PanicLocation>,
    },
    Pipeline {
        error: String,
    },
    PaintPanic {
        render_object: &'static str,
        render_id: flui_foundation::RenderId,
        site: crate::frame_failure::PaintPanicSite,
        message: PanicText,
        unreported: u32,
    },
    RecoveredPanic {
        hook: flui_view::__runtime::LifecycleHook,
    },
    DeviceLost {
        recovery: crate::frame_failure::DeviceRecovery,
    },
    GpuFault {
        fault: flui_foundation::GpuFault,
    },
    CallbackPanic {
        message: PanicText,
        internal_invariant: bool,
    },
}

fn install_collecting_handler(ui_runtime: &UiRuntime) -> Rc<RefCell<Vec<SeenFailure>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        let kind = match &report.kind {
            FrameFailureKind::SamplingPanic {
                first,
                blocking,
                admitted_attempt,
                message,
                internal_invariant,
                ..
            } => SeenKind::SamplingPanic {
                first: *first,
                blocking: *blocking,
                admitted_attempt: *admitted_attempt,
                message: message.clone(),
                internal_invariant: *internal_invariant,
            },
            FrameFailureKind::SegmentPanic {
                message,
                phase,
                internal_invariant,
                panic_location,
            } => SeenKind::SegmentPanic {
                message: message.clone(),
                phase: *phase,
                internal_invariant: *internal_invariant,
                panic_location: panic_location.clone(),
            },
            FrameFailureKind::Pipeline { error } => SeenKind::Pipeline {
                error: error.to_string(),
            },
            FrameFailureKind::PaintPanic {
                render_object,
                render_id,
                site,
                message,
                unreported,
                ..
            } => SeenKind::PaintPanic {
                render_object,
                render_id: *render_id,
                site: *site,
                message: message.clone(),
                unreported: *unreported,
            },
            FrameFailureKind::RecoveredPanic { hook, .. } => {
                SeenKind::RecoveredPanic { hook: *hook }
            }
            FrameFailureKind::CallbackPanic {
                message,
                internal_invariant,
                ..
            } => SeenKind::CallbackPanic {
                message: message.clone(),
                internal_invariant: *internal_invariant,
            },
            FrameFailureKind::DeviceLost { recovery } => SeenKind::DeviceLost {
                recovery: *recovery,
            },
            FrameFailureKind::GpuFault { fault } => SeenKind::GpuFault { fault: *fault },
            FrameFailureKind::DestructorPanic { .. } => {
                unreachable!("no destructor of a removed value panics here")
            }
        };
        sink.borrow_mut().push(SeenFailure {
            presentation: report.address.presentation_id,
            ui_runtime: report.address.ui_runtime_id,
            disposition: report.disposition,
            consecutive: report.consecutive_failures,
            kind,
        });
    })));
    seen
}

/// Silence the default panic hook for the duration of `f` so the
/// intentional panics these tests throw do not spam captured
/// output; the panics themselves still unwind normally.
fn with_quiet_panics<R>(f: impl FnOnce() -> R) -> R {
    // RAII, not a trailing `set_hook`: the panic hook is
    // process-global, so if `f` itself panics out of this helper
    // (an assertion failure inside the closure), a non-guarded
    // restore would be skipped and every LATER test in the same
    // process would run with silenced panic diagnostics. nextest
    // is process-per-test, but plain `cargo test` shares one
    // process — restore must survive the unwind.
    type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>;
    struct HookRestore(Option<PanicHook>);
    impl Drop for HookRestore {
        fn drop(&mut self) {
            if let Some(hook) = self.0.take() {
                std::panic::set_hook(hook);
            }
        }
    }
    let _restore = HookRestore(Some(std::panic::take_hook()));
    std::panic::set_hook(Box::new(|_| {}));
    f()
}

// ====================================================================
// The frame-transaction boundary itself: whatever escapes a
// presentation's build+layout+paint segment — of any origin — must
// be contained at `UiRuntime::draw_frame_entered`'s per-presentation
// `catch_unwind`, not unwind out of the ui_runtime pump. Before that
// boundary existed, ANY panic reaching this deep (a bug in FLUI's
// own pipeline, a user callback nothing else had caught) unwound
// straight through the ui_runtime's per-presentation loop and killed the
// process via the runner's `resume_unwind`.
//
// User lifecycle hooks have narrower per-child boundaries,
// including dense reconcile insertion and GlobalKey retake. They do
// not exercise this outer presentation boundary. The headline test
// therefore uses the dedicated segment probe to inject an unwind at
// precisely this boundary without depending on a lifecycle escape.
// ====================================================================

/// The headline containment claim, driven through a one-shot segment
/// probe: the panic is contained to presentation A's own frame, the
/// pump returns, sibling B's segment still runs and presents in the
/// same pump, the typed report names A with causal detail, a retry is
/// armed, and the next pump recovers A cleanly. The probe runs before
/// `WidgetsBinding::draw_frame`, so this test intentionally makes no
/// building-flag claim; lifecycle insertion panics are bounded by
/// the dense reconciler itself.
///
/// A test of its own, outside `frame_failure_containment_matrix`: it records where the probe
/// panicked, and the matrix runs its cases in one process, where a case that restores an older
/// panic hook ends the recording for every later one (ADR-0537, "Known limits").
#[test]
fn an_escaped_segment_panic_is_contained_to_its_own_presentation_and_the_sibling_still_frames() {
    let mut ui_runtime = UiRuntime::for_test();
    let a_id = ui_runtime.presentation_id();
    let b_id = ui_runtime.install_second_presentation_for_test();
    let seen = install_collecting_handler(&ui_runtime);
    ui_runtime
        .attach_root_widget(&SizedBox::new(10.0, 10.0))
        .expect("A attaches");
    ui_runtime
        .attach_root_widget_to_for_test(b_id, &SizedBox::new(20.0, 20.0))
        .expect("B attaches");

    let mut backend = ScriptedSink::always_presents();

    // Pump 1: both presentations mount and frame cleanly.
    assert!(
        ui_runtime.render_frame(&mut backend),
        "pump 1: a clean two-presentation frame must present"
    );
    assert!(seen.borrow_mut().is_empty(), "no failures yet");
    let a_frames_after_pump_1 = ui_runtime.presentations.primary().frames_rendered();
    let b_flushes_after_pump_1 = ui_runtime
        .presentations
        .get(b_id)
        .expect("B installed")
        .flush_count();

    // Inject exactly one segment failure for A. The closure remains
    // installed for pump 3 but disarms itself before panicking, so
    // the clean retry also proves the presentation can make progress.
    let probe_armed = Rc::new(Cell::new(true));
    let armed = Rc::clone(&probe_armed);
    let probe_line = Rc::new(Cell::new(0));
    let raised_at = Rc::clone(&probe_line);
    ui_runtime.presentations.primary().set_segment_probe(
        SegmentPhase::Build,
        Some(Box::new(move |_| {
            raised_at.set(line!() + 1);
            assert!(
                !armed.replace(false),
                "segment probe — intentional test panic"
            );
        })),
    );
    ui_runtime.request_redraw();
    // Give B real work too, so this same pump proves B's segment
    // still runs AFTER A's failure (A is primary and iterates
    // first).
    ui_runtime.enter(|ui_runtime| {
        let b = ui_runtime.presentations.get(b_id).expect("B installed");
        b.pipeline().with_mut(|owner| {
            if let Some(root_id) = owner.root_id() {
                owner.mark_needs_paint(root_id);
            }
        });
    });
    ui_runtime.mark_rendered();

    // Pump 2: A's segment probe panics. The pump must return and B
    // must still frame after A's earlier failure.
    // The hook is installed outside any quiet hook: a quiet scope that installed it would put its
    // own hook back as it ends, and every later test of this process would record nothing
    // (ADR-0537). The probe's panic message is printed.
    flui_foundation::panic::location::install_hook();
    let outcome = catch_unwind(AssertUnwindSafe(|| ui_runtime.render_frame(&mut backend)));
    let presented = outcome.expect(
        "a panic escaping one presentation's segment must be contained at the \
         frame-transaction boundary, not unwind out of the ui_runtime pump",
    );
    assert!(
        presented,
        "sibling B's own segment must still produce and present in the same pump"
    );
    assert_eq!(
        ui_runtime.presentations.primary().frames_rendered(),
        a_frames_after_pump_1,
        "A's failed segment must not be counted as rendered"
    );
    assert_eq!(
        ui_runtime
            .presentations
            .get(b_id)
            .expect("B installed")
            .flush_count(),
        b_flushes_after_pump_1 + 1,
        "B's segment must run despite A's earlier failure in the same loop"
    );
    assert!(
        ui_runtime
            .presentations
            .primary()
            .failure_retry_at()
            .is_some(),
        "a contained frame failure must arm a retry, not settle as rendered"
    );
    assert!(
        ui_runtime.next_wake().is_some(),
        "the retry deadline is what wakes the host"
    );
    {
        let seen = seen.borrow_mut();
        assert_eq!(seen.len(), 1, "exactly one failure report: {seen:?}");
        assert_eq!(seen[0].presentation, a_id, "the report must name A");
        assert_eq!(seen[0].ui_runtime, ui_runtime.id());
        assert_eq!(seen[0].disposition, FailureDisposition::FrameDropped);
        assert_eq!(seen[0].consecutive, 1);
        match &seen[0].kind {
            SeenKind::SegmentPanic {
                message,
                phase,
                internal_invariant,
                panic_location,
            } => {
                #[cfg(debug_assertions)]
                {
                    let PanicText::Verbatim(message) = message else {
                        panic!("debug-default report must retain the panic text: {message:?}");
                    };
                    assert!(
                        message.contains("segment probe"),
                        "causal detail (the panic message) must reach the report; got \
                         {message:?}"
                    );
                    let raised = panic_location
                        .as_ref()
                        .expect("a debug-default report names the line that raised the panic");
                    assert_eq!((raised.file(), raised.line()), (file!(), probe_line.get()));
                }
                #[cfg(not(debug_assertions))]
                assert_eq!(
                    message,
                    &PanicText::Redacted,
                    "release-default reports must retain no panic text"
                );
                #[cfg(not(debug_assertions))]
                assert_eq!(panic_location, &None, "a release build records no location");
                assert_eq!(*phase, SegmentPhase::Build);
                assert!(
                    !internal_invariant,
                    "an application panic carries no BUG: prefix"
                );
            }
            other => panic!("expected SegmentPanic, got {other:?}"),
        }
    }

    // Pump 3: the probe is now disarmed. Give A real pipeline work so
    // the retry proves that presentation resumes normal progress.
    ui_runtime.enter(|ui_runtime| {
        let a = ui_runtime.presentations.get(a_id).expect("A installed");
        a.pipeline().with_mut(|owner| {
            if let Some(root_id) = owner.root_id() {
                owner.mark_needs_paint(root_id);
            }
        });
    });
    assert!(ui_runtime.wait_out_failure_retry_for_test());
    ui_runtime.request_redraw();
    let presented = with_quiet_panics(|| {
        catch_unwind(AssertUnwindSafe(|| ui_runtime.render_frame(&mut backend)))
    })
    .expect("the recovery pump must not panic");
    assert!(presented, "the recovery pump must present");
    assert_eq!(
        ui_runtime.presentations.primary().frames_rendered(),
        a_frames_after_pump_1 + 1,
        "A's clean retry must resume rendering"
    );
    assert_eq!(
        seen.borrow_mut().len(),
        1,
        "the one-shot probe must not produce a second failure report"
    );
}

/// The consecutive-failure streak counts uninterrupted failures and
/// resets once a frame commits the current tree (ADR-0334 §2) — the field an
/// embedder keys escalation off.
pub(crate) fn consecutive_failures_count_up_and_reset_on_a_presented_frame() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(10.0, 10.0))
        .expect("attaches");
    let seen = install_collecting_handler(&ui_runtime);
    let mut backend = ScriptedSink::always_presents();

    let probe_armed = Rc::new(Cell::new(true));
    let armed = Rc::clone(&probe_armed);
    ui_runtime.presentations.primary().set_segment_probe(
        SegmentPhase::Build,
        Some(Box::new(move |_| {
            assert!(!armed.get(), "segment probe — intentional test panic");
        })),
    );

    let pump = |ui_runtime: &UiRuntime, backend: &mut ScriptedSink| {
        // Each pump is the one the host makes when the retry deadline comes.
        ui_runtime.wait_out_failure_retry_for_test();
        ui_runtime.request_redraw();
        ui_runtime.mark_rendered();
        with_quiet_panics(|| catch_unwind(AssertUnwindSafe(|| ui_runtime.render_frame(backend))))
            .expect("every failure must be contained")
    };

    pump(&ui_runtime, &mut backend); // fails: streak 1
    pump(&ui_runtime, &mut backend); // fails: streak 2
    probe_armed.set(false);
    pump(&ui_runtime, &mut backend); // clean and presented: streak resets
    probe_armed.set(true);
    pump(&ui_runtime, &mut backend); // fails: streak restarts at 1

    let consecutive: Vec<u32> = seen
        .borrow_mut()
        .iter()
        .map(|failure| failure.consecutive)
        .collect();
    assert_eq!(
        consecutive,
        vec![1, 2, 1],
        "two uninterrupted failures count 1,2; a presented frame resets; the next \
         failure restarts at 1"
    );
}

/// Root render box whose layout panics — local twin of the sibling
/// module's private helper, for the pipeline-error report test.
#[derive(Debug)]
struct PanicOnLayoutForReportBox;

impl flui_foundation::inspect::Inspect for PanicOnLayoutForReportBox {
    fn kind(&self) -> &'static str {
        "PanicOnLayoutForReportBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for PanicOnLayoutForReportBox {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        panic!("PanicOnLayoutForReportBox::perform_layout -- intentional test panic");
    }
}

/// The pipeline-report variant of the handler blind spot: that
/// delivery happens INSIDE the segment (from
/// `draw_frame_for_presentation`'s `Err` arm), so before the fix
/// the boundary caught the HANDLER's panic as a segment panic and
/// re-reported it — invoking the same panicking handler a second
/// time, outside any catch. Containment at the delivery site
/// means exactly one delivery, of the Pipeline kind, per failure.
pub(crate) fn a_panicking_handler_during_a_pipeline_report_is_delivered_once_not_re_reported() {
    let ui_runtime = UiRuntime::for_test();
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&delivered);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        sink.borrow_mut().push(match &report.kind {
            FrameFailureKind::SamplingPanic { .. } => "sampling_panic",
            FrameFailureKind::SegmentPanic { .. } => "segment_panic",
            FrameFailureKind::Pipeline { .. } => "pipeline",
            FrameFailureKind::RecoveredPanic { .. } => "recovered_panic",
            FrameFailureKind::PaintPanic { .. } => "paint_panic",
            FrameFailureKind::CallbackPanic { .. } => "callback_panic",
            FrameFailureKind::DeviceLost { .. } => "device_lost",
            FrameFailureKind::GpuFault { .. } => "gpu_fault",
            FrameFailureKind::DestructorPanic { .. } => "destructor_panic",
        });
        panic!("FrameFailureHandler — intentional embedder-bug test panic");
    })));
    ui_runtime.pipeline_for_test().with_mut(|owner| {
        let root_id = owner.insert(Box::new(PanicOnLayoutForReportBox)
            as Box<
                dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::BoxProtocol>,
            >);
        owner.set_root_id(Some(root_id));
    });

    let mut backend = ScriptedSink::always_presents();
    let presented = with_quiet_panics(|| {
        catch_unwind(AssertUnwindSafe(|| ui_runtime.render_frame(&mut backend)))
    })
    .expect("a handler panic during a pipeline report must be contained");
    assert!(!presented);
    assert_eq!(
        delivered.borrow_mut().as_slice(),
        ["pipeline"],
        "one failure, one delivery, of the pipeline kind — the handler's own \
         panic must not be re-reported as a segment panic (which would invoke \
         the panicking handler a second time)"
    );
}

struct CountedDrop(Arc<std::sync::atomic::AtomicUsize>);
impl Drop for CountedDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// How many opaque payloads `opaque_failure` raised in this child process.
static OPAQUE_RAISED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn opaque_failure(drops: &Arc<std::sync::atomic::AtomicUsize>) -> ! {
    OPAQUE_RAISED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    std::panic::panic_any((
        CountedDrop(Arc::clone(drops)),
        CountedDrop(Arc::clone(drops)),
    ));
}

struct FailingDiagnostics(Arc<std::sync::atomic::AtomicUsize>);
impl tracing::Subscriber for FailingDiagnostics {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::ERROR {
            opaque_failure(&self.0);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

pub(crate) fn run_opaque_frame_child(kind: &str) {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(10.0, 10.0))
        .expect("root attaches");
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let handler_drops = Arc::clone(&drops);
    let fail_handler = matches!(kind, "handler" | "competition");
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        assert!(matches!(report.kind, FrameFailureKind::SegmentPanic { .. }));
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if fail_handler {
            opaque_failure(&handler_drops);
        }
    })));
    let armed = Rc::new(Cell::new(true));
    let probe = Rc::clone(&armed);
    let producer_drops = Arc::clone(&drops);
    let fail_producer = matches!(kind, "producer" | "competition");
    ui_runtime.presentations.primary().set_segment_probe(
        SegmentPhase::Build,
        Some(Box::new(move |_| {
            if probe.replace(false) {
                if fail_producer {
                    opaque_failure(&producer_drops);
                }
                panic!("original frame failure");
            }
        })),
    );
    let mut backend = ScriptedSink::always_presents();
    let diagnostics = matches!(kind, "diagnostics" | "competition")
        .then(|| tracing::subscriber::set_default(FailingDiagnostics(Arc::clone(&drops))));
    assert!(
        !ui_runtime.render_frame(&mut backend),
        "failed frame is never submitted"
    );
    drop(diagnostics);
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one authoritative report"
    );
    assert!(
        ui_runtime.wait_out_failure_retry_for_test(),
        "the failure armed its retry"
    );
    assert!(
        ui_runtime.render_frame(&mut backend),
        "next automatic retry presents"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    drop(ui_runtime);
    let dropped = drops.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        dropped == 2 * OPAQUE_RAISED.load(std::sync::atomic::Ordering::SeqCst) && dropped > 0,
        "every opaque payload is destroyed, none is retained: {dropped}"
    );
}

fn opaque_frame_child(kind: &str) {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "ui_runtime::tests::frame_failure_containment_matrix",
            "--nocapture",
        ])
        .env("FLUI_OPAQUE_FRAME_CHILD", kind)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn frame child");
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().expect("child status").is_none() {
        if Instant::now() >= deadline {
            child.kill().expect("kill blocked child");
            let output = child.wait_with_output().expect("reap child");
            panic!("frame failure containment blocked: {output:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().expect("child output");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "opaque frame failure containment failed: {output:?}"
    );
}

pub(crate) fn a_segment_opaque_payload_is_dropped_and_the_frame_recovers() {
    opaque_frame_child("producer");
}
pub(crate) fn an_opaque_handler_failure_preserves_frame_recovery() {
    opaque_frame_child("handler");
}
pub(crate) fn opaque_diagnostics_cannot_suppress_the_frame_handler() {
    opaque_frame_child("diagnostics");
}
pub(crate) fn competing_opaque_frame_failures_keep_one_report_and_retry() {
    opaque_frame_child("competition");
}

/// A callback panic the host contained reaches the registered handler as
/// exactly one contained `CallbackPanic`, addressed to the presentation the
/// host named, with the panic's text; the dropped-frame streak is untouched.
#[test]
fn a_contained_callback_panic_reports_once() {
    let ui_runtime = UiRuntime::for_test();
    let seen = install_collecting_handler(&ui_runtime);
    let address = flui_foundation::PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.presentation_id(),
    };
    let payload: Box<dyn std::any::Any + Send> = Box::new("tap handler — intentional test panic");

    ui_runtime.report_contained_panic(address, &*payload, None);

    let seen = seen.borrow_mut();
    assert_eq!(
        seen.len(),
        1,
        "one contained callback panic is one report: {seen:?}"
    );
    assert_eq!(
        seen[0],
        SeenFailure {
            presentation: address.presentation_id,
            ui_runtime: address.ui_runtime_id,
            disposition: FailureDisposition::Contained,
            consecutive: 0,
            kind: SeenKind::CallbackPanic {
                message: crate::frame_failure::panic_text(
                    ui_runtime.frame_failure_detail_for_test(),
                    &*payload,
                ),
                internal_invariant: false,
            },
        }
    );
}

/// A semantics subscriber that panics on a frame's report does not fail the
/// frame, and the finding it left unreported is retried: the presentation
/// asks for another frame, though nothing else is pending.
pub(crate) fn a_panicking_semantics_report_schedules_its_retry() {
    /// Panics on each semantics warning.
    struct Panicking;
    impl tracing::Subscriber for Panicking {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            assert!(
                !event.metadata().target().starts_with("flui_semantics"),
                "semantics subscriber -- intentional test panic"
            );
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let ui_runtime = UiRuntime::for_test();
    // A button does not carry `selected`: the frame leaves it out and queues
    // a diagnostic.
    ui_runtime
        .attach_root_widget(
            &flui_widgets::Semantics::new()
                .container(true)
                .label("Send")
                .role(flui_semantics::SemanticsRole::Button)
                .selected(true)
                .child(SizedBox::new(10.0, 10.0)),
        )
        .expect("attaches");
    let primary = ui_runtime.presentations.primary();
    primary
        .semantics_host()
        .set_platform_semantics_enabled(true);
    let mut backend = ScriptedSink::always_presents();

    ui_runtime.request_redraw();
    ui_runtime.mark_rendered();
    let drawn = tracing::subscriber::with_default(Panicking, || {
        with_quiet_panics(|| {
            catch_unwind(AssertUnwindSafe(|| ui_runtime.render_frame(&mut backend)))
        })
    });
    assert!(drawn.is_ok(), "the subscriber's panic is contained");
    assert!(
        primary.pipeline().try_with_layout(|_| ()).is_some(),
        "the frame stands"
    );
    assert!(
        primary.take_redraw_pending(),
        "the unreported finding asks for the frame that retries it"
    );
    assert_ne!(
        primary
            .pipeline()
            .with_mut(flui_rendering::PipelineOwner::take_semantics_diagnostics),
        [],
        "what the subscriber left unreported went back to the pipeline"
    );
}

/// A button that declares `selected`, which a button does not carry, is left
/// out of every publication.
fn selected_button() -> flui_widgets::Semantics {
    flui_widgets::Semantics::new()
        .container(true)
        .label("Send")
        .role(flui_semantics::SemanticsRole::Button)
        .selected(true)
        .child(SizedBox::new(10.0, 10.0))
}

/// A frame reports the pipeline's semantics diagnostics once its checkout is
/// released, so none stays queued after the draw; the findings themselves
/// were recorded by the frame.
pub(crate) fn a_frame_reports_its_semantics_diagnostics() {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&selected_button())
        .expect("attaches");
    let primary = ui_runtime.presentations.primary();
    primary
        .semantics_host()
        .set_platform_semantics_enabled(true);

    let scene = ui_runtime.draw_frame(BoxConstraints::tight(flui_foundation::geometry::Size::new(
        100.0, 100.0,
    )));
    assert!(scene.is_some(), "the frame painted");
    assert_ne!(
        primary
            .pipeline()
            .with_mut(flui_rendering::PipelineOwner::take_unchecked_semantics_diagnostics),
        [],
        "the frame left the button's `selected` out"
    );
    assert_eq!(
        primary
            .pipeline()
            .with_mut(flui_rendering::PipelineOwner::take_semantics_diagnostics),
        [],
        "the frame reported it"
    );
}

/// A hover refresh whose hit test a render object panicked in answered only in part, so the
/// next frame probes the resting mouse again though nothing a hit test reads has moved, and
/// hover comes back to what the tree shows; a frame after that one, with nothing moved, probes
/// nobody (issue #3589). So too when the exit that partial answer caused panics and unwinds
/// out of the refresh.
///
/// Red-check: leave the partial refresh remembered, and the next frame probes nobody.
/// ```diff
/// src/ui_runtime/frame.rs
/// -            presentation.gestures().mouse_tracker().forget_refresh();
/// ```
/// Red-check: forget it inside the refresh's own containment, and the panicking exit skips the
/// forgetting.
/// ```diff
/// src/ui_runtime/frame.rs
/// -                result
/// -            });
/// -        });
/// +                result
/// +            });
/// +            if partial.get() {
/// +                presentation.gestures().mouse_tracker().forget_refresh();
/// +            }
/// +        });
/// @@
/// -        if partial.get() {
/// -            presentation.gestures().mouse_tracker().forget_refresh();
/// -        }
/// -        let mut first = hit_panic.into_inner();
/// +        let mut first = hit_panic.into_inner();
/// ```
pub(crate) fn a_hover_refresh_a_render_object_panicked_in_is_run_again() {
    hover_after_a_partial_refresh(false);
    hover_after_a_partial_refresh(true);
}

fn hover_after_a_partial_refresh(exit_panics: bool) {
    use std::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;

    use flui_foundation::Single;
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{PointerEvent, PointerKind, make_move_event_for_id};
    use flui_interaction::ids::InputSurface;
    use flui_rendering::{BoxHitTestContext, parent_data::BoxParentData, traits::RenderBox};
    use flui_view::{Child, IntoView, RenderView, View};
    use flui_widgets::{MouseRegion, SizedBox};

    /// How often the box was hit-tested, and whether its next hit test panics.
    #[derive(Debug, Default)]
    struct Probes {
        count: Cell<u32>,
        panics: Cell<bool>,
    }
    /// Counts its hit tests and hit-tests its child only through itself.
    #[derive(Debug)]
    struct ProbedBox {
        probes: Rc<Probes>,
        has_child: bool,
    }
    impl flui_foundation::inspect::Inspect for ProbedBox {
        fn kind(&self) -> &'static str {
            "ProbedBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for ProbedBox {
        type Arity = Single;
        type ParentData = BoxParentData;

        flui_rendering::forward_single_child_box_layout!();

        flui_rendering::forward_single_child_box_queries!();

        fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
            self.probes.count.set(self.probes.count.get() + 1);
            assert!(
                !self.probes.panics.get(),
                "a render object that cannot be hit now"
            );
            ctx.is_within_own_size() && ctx.hit_test_child_at_offset(0, Offset::ZERO)
        }
    }
    #[derive(Clone)]
    struct Probed {
        probes: Rc<Probes>,
        child: Child,
    }
    impl RenderView for Probed {
        type Protocol = flui_rendering::protocol::BoxProtocol;
        type RenderObject = ProbedBox;
        fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> ProbedBox {
            ProbedBox {
                probes: Rc::clone(&self.probes),
                has_child: false,
            }
        }
        fn update_render_object(
            &self,
            _ctx: &flui_view::RenderObjectContext<'_>,
            _render_object: &mut ProbedBox,
        ) -> flui_rendering::RenderUpdateImpact {
            flui_rendering::RenderUpdateImpact::NONE
        }
        flui_view::single_child_view_children!();
    }
    impl View for Probed {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::render_variable(self)
        }
    }

    let probes = Rc::new(Probes::default());
    let hover = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let (entered, exited) = (Rc::clone(&hover), Rc::clone(&hover));
    let region = MouseRegion::new()
        .on_enter(move |_, _, _| entered.borrow_mut().push("enter"))
        .on_exit(move |_, _, _| {
            exited.borrow_mut().push("exit");
            assert!(!exit_panics, "an exit that panics");
        })
        .child(SizedBox::new(100.0, 100.0));
    let ui_runtime = UiRuntime::for_test();
    let id = ui_runtime.presentation_id();
    ui_runtime
        .enter(|ui_runtime| {
            ui_runtime.attach_root_widget_to_for_test(
                id,
                &Probed {
                    probes: Rc::clone(&probes),
                    child: Child::some(region),
                }
                .into_view(),
            )
        })
        .expect("the box attaches");
    let frame = || {
        ui_runtime.enter(|ui_runtime| ui_runtime.render_frame(&mut ScriptedSink::always_presents()))
    };
    let _ = frame();

    let mut moved = make_move_event_for_id(
        flui_interaction::ids::PointerId::try_from(3_u64).expect("nonzero"),
        Offset::new(10.0, 10.0),
        PointerKind::Mouse,
    )
    .expect("finite test position");
    let PointerEvent::Move(update) = &mut moved else {
        unreachable!("the move helper builds a move")
    };
    update.buttons = flui_interaction::events::pointer::PointerButtons::NONE;
    ui_runtime.enter(|ui_runtime| {
        ui_runtime.handle_input_on(id, InputSurface::Window, PlatformInput::Pointer(moved));
    });
    let _ = frame();
    let _ = frame();
    assert_eq!(*hover.borrow(), ["enter"], "the mouse rests on the region");
    let settled = probes.count.get();
    let _ = frame();
    assert_eq!(probes.count.get(), settled, "an idle frame probes nobody");

    // A repaint moves the revision; its refresh's hit test panics in the box, and the region,
    // missing from that answer, is exited.
    probes.panics.set(true);
    ui_runtime
        .presentations
        .get(id)
        .expect("installed")
        .renderer()
        .root_pipeline_owner()
        .with_mut(|owner| {
            let root = owner.root_id().expect("a root");
            owner.mark_needs_paint(root);
        });
    catch_unwind(AssertUnwindSafe(frame))
        .expect_err("the hit test's panic is raised after the frame");
    assert_eq!(
        probes.count.get(),
        settled + 1,
        "the repaint's refresh probed"
    );
    assert_eq!(*hover.borrow(), ["enter", "exit"], "the answer in part");
    probes.panics.set(false);

    let _ = frame();
    assert_eq!(
        probes.count.get(),
        settled + 2,
        "the refresh that answered in part runs again (exit panics: {exit_panics})"
    );
    assert_eq!(
        *hover.borrow(),
        ["enter", "exit", "enter"],
        "and hover follows the tree"
    );
    let _ = frame();
    assert_eq!(probes.count.get(), settled + 2, "and then holds");
}
