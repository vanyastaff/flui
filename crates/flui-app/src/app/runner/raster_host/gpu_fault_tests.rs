//! A frame the GPU refused reaches the window's UI runtime as a
//! `FrameFailureKind::GpuFault`, whether the host drew it inline or the
//! raster thread settled it later (ADR-0460 §2).

use std::cell::RefCell;
use std::rc::Rc;

use flui_engine::{Error as EngineError, device::DeviceHealth, testing::ScriptedAnswer};
use flui_foundation::{GpuFault, PresentationAddress};
use flui_runtime::frame_failure::{FrameFailureHandler, FrameFailureKind};

use super::RasterSlot;
use super::raster_slot::ThreadSettled;
use super::tests::{SIZE, THREAD_WAIT, threaded_host_at, window_frame, window_shown};
use crate::app::ui_runtime::UiRuntime;

fn refused(fault: GpuFault) -> ScriptedAnswer {
    ScriptedAnswer::Fail(EngineError::Gpu {
        fault,
        message: format!("the device refused the frame ({fault})"),
    })
}

/// The GPU faults `ui_runtime` reports from here on.
fn reported_faults(ui_runtime: &UiRuntime) -> Rc<RefCell<Vec<GpuFault>>> {
    let faults = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&faults);
    ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        if let FrameFailureKind::GpuFault { fault, .. } = report.kind {
            seen.borrow_mut().push(fault);
        }
    })));
    faults
}

/// Red-check: take the inline path's GPU fault in `RasterSlot` and hand it to nobody, and the
/// runtime reports no fault.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_with(|host| host.take_last_fault(address))
/// +            .try_with(|host| host.take_last_fault(address).filter(|_| false))
/// ```
#[test]
fn an_inline_frame_the_gpu_refused_reports_its_fault_to_the_runtime() {
    let (mut ui_runtime, mut slot, slots) = window_shown();
    let faults = reported_faults(&ui_runtime);
    slots.script_render(refused(GpuFault::OutOfMemory));
    assert!(!window_frame(&mut slot, &mut ui_runtime), "not presented");
    assert_eq!(*faults.borrow(), [GpuFault::OutOfMemory]);
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the retry presents"
    );
    assert_eq!(*faults.borrow(), [GpuFault::OutOfMemory], "reported once");
}

/// Red-check: settle without the fault in the host's settlement and the runtime reports no fault.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                    .fault(settlement.fault),
/// +                    .fault(None),
/// ```
#[test]
fn a_threaded_frame_the_gpu_refused_reports_its_fault_to_the_runtime() {
    let mut ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
        .expect("the root attaches");
    let faults = reported_faults(&ui_runtime);
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    let (shared, slots, _wakes) = threaded_host_at(at, None);
    slots.script_render(refused(GpuFault::Validation));
    let mut slot = RasterSlot {
        host: shared,
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    ui_runtime.mark_primary_needs_full_repaint();
    let _queued = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
    let started = std::time::Instant::now();
    let mut settled = ThreadSettled::Nothing;
    while settled == ThreadSettled::Nothing && started.elapsed() < THREAD_WAIT {
        let caught;
        (settled, caught) = slot.settle(&mut ui_runtime);
        assert!(caught.into_payload().is_none(), "nothing panicked");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(settled, ThreadSettled::NotPresented);
    assert_eq!(*faults.borrow(), [GpuFault::Validation]);
}

/// On an inline host (as on browser WebGPU), a late error-scope fault for an
/// optimistically presented frame turns the executor during `settle`, drains
/// the late fault, forgets the slot's diff base, reports
/// `FrameFailureKind::GpuFault` to the runtime, and repaints in full on the
/// next frame (ADR-0460 §1, §2).
#[test]
fn an_inline_late_gpu_fault_wakes_and_corrects_the_settled_frame() {
    let (mut ui_runtime, mut slot, slots) = window_shown();
    let faults = reported_faults(&ui_runtime);
    slots.set_async_error_scopes(true);

    // Draw a frame that presents optimistically while its error scopes stay pending.
    ui_runtime.mark_primary_needs_full_repaint();
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "presents optimistically"
    );
    assert_eq!(
        *faults.borrow(),
        [],
        "no fault reported before scope resolves"
    );
    let (slot_id, epoch) = slots
        .renders()
        .last()
        .map(|(id, _)| (*id, flui_foundation::FrameEpoch::from_raw(2)))
        .expect("a render ran");
    assert_eq!(slots.pending_error_scope_draws(slot_id), 1);

    // Resolve the frame's error scopes with a late Validation fault.
    slots.answer_error_scopes(slot_id, epoch, [None, Some(GpuFault::Validation), None]);
    let (settled, caught) = slot.settle(&mut ui_runtime);
    assert!(caught.into_payload().is_none(), "nothing panicked");
    assert_eq!(settled, ThreadSettled::NotPresented);
    assert_eq!(*faults.borrow(), [GpuFault::Validation]);
    assert!(
        ui_runtime.needs_redraw(),
        "late fault arms a retry redraw on the UI runtime"
    );

    // The retry frame presents cleanly and does not re-report the earlier fault.
    assert!(window_frame(&mut slot, &mut ui_runtime), "retry presents");
    assert_eq!(*faults.borrow(), [GpuFault::Validation], "reported once");
}

/// A panic raised by the runtime's wake inside `settle_late_faults` is kept as
/// the first panic when subsequent wake work also panics (ADR-0281, ADR-0460).
#[test]
fn a_panic_in_settle_late_faults_is_kept_when_follow_up_work_also_panics() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use flui_engine::testing::{FakeWindow, ScriptedSlots};
    use flui_foundation::panic::{discard_payload, payload_text};

    use super::{RasterFactory, RasterPlacement, SharedRasterHost};
    use crate::app::ui_runtime::RuntimeHostServices;

    let arm_wake_panic = Arc::new(AtomicBool::new(false));
    let panic_on_wake = Arc::clone(&arm_wake_panic);
    let mut ui_runtime = UiRuntime::try_new(
        Rc::new(flui_platform::testing::MockWindow::new()) as Rc<dyn flui_platform::PlatformWindow>,
        1.0,
        RuntimeHostServices::new(
            Arc::new(move || {
                assert!(
                    !panic_on_wake.load(Ordering::SeqCst),
                    "late fault wake panic"
                );
            }),
            Arc::new(AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime");
    ui_runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
        .expect("root attaches");
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(1)),
                None,
                at,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
        })
        .expect("the host is idle")
        .expect("the scripted backend attaches any window");
    let mut slot = RasterSlot {
        host: shared,
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    slots.set_async_error_scopes(true);

    ui_runtime.mark_primary_needs_full_repaint();
    assert!(window_frame(&mut slot, &mut ui_runtime));
    let slot_id = slots.renders().last().expect("a render ran").0;
    slots.answer_error_scopes(
        slot_id,
        flui_foundation::FrameEpoch::from_raw(1),
        [None, Some(GpuFault::Validation), None],
    );

    arm_wake_panic.store(true, Ordering::SeqCst);
    let (_, mut caught) = slot.settle_late_faults(&mut ui_runtime);
    let _follow_up = caught.contain(|| panic!("follow-up wake panic"));
    let payload = caught
        .into_payload()
        .expect("first panic from settle_late_faults is retained");
    assert_eq!(payload_text(&*payload), Some("late fault wake panic"));
    discard_payload(payload);
}
