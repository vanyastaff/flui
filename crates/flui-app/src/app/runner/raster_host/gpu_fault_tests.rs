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

/// Red-check: drop the inline path's `take_gpu_fault` in `RasterSlot` and
/// the runtime reports no fault.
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

/// Red-check: settle without `.fault(settlement.fault)` in the host's
/// settlement and the runtime reports no fault.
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
