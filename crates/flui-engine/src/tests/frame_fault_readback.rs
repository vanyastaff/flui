//! A frame the device refused, on the GPU: its error reaches the frame's
//! outcome before the frame commits (ADR-0460 §1), and the debt it took goes
//! back to the tracker in full (§3).
//!
//! Every test drives [`RetainedCapture`](crate::tests::retained_capture::RetainedCapture),
//! which runs each frame through the windowed renderer's own `FrameProtocol`.

use flui_foundation::{
    GpuFault,
    geometry::Rect,
    panic::{FirstPanic, discard_payload},
};
use flui_layer::{FullReason, ResyncReason, Scene, SceneBuilder};
use flui_painting::{Canvas, paint::Paint, styling::Color};

use crate::error::Error;
use crate::frame::damage::FramePlan;
use crate::tests::retained_capture::{RefusedCall, RetainedCapture};

const SIDE: u32 = 64;

/// The full repaint a frame that was not shown gives back.
const RESET: FullReason = FullReason::Resync(ResyncReason::RasterReset);

fn filled(color: Color) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(color),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A capture that draws through its retained target, with a committed
/// frame and a partial one drawn, so it holds its single retained image.
fn warm_capture() -> Option<RetainedCapture> {
    let renderer = crate::tests::support::renderer_or_skip()?;
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.require_intermediate();
    capture.mark_full_repaint();
    capture
        .render_scene(&filled(Color::GREEN))
        .expect("a full frame");
    capture.mark_dirty(Rect::from_xywh(8.0, 8.0, 8.0, 8.0));
    capture
        .render_scene(&filled(Color::GREEN))
        .expect("a partial frame");
    assert!(matches!(
        capture.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));
    assert!(capture.holds_retained_target());
    Some(capture)
}

fn gpu_fault(rendered: &crate::error::Result<crate::executor::PresentOutcome>) -> Option<GpuFault> {
    match rendered {
        Err(Error::Gpu { fault, .. }) => Some(*fault),
        _ => None,
    }
}

/// A frame whose window caught a fault is not committed: it returns
/// `Error::Gpu`, drops the retained target (where an object wgpu returned
/// invalid may live), reports no counters, and gives its debt back in full,
/// so the next frame repaints the whole target into a fresh one.
///
/// Red-check: keep the retained target through a faulted frame in
/// `FrameProtocol::run` and it outlives the frame.
/// ```diff
/// src/frame/protocol.rs
/// -            self.retained.fault();
/// ```
/// Read no fault and the frame presents.
/// ```diff
/// src/frame/protocol.rs
/// -        if let Some(captured) = scope.fault() {
/// +        if let Some(captured) = scope.fault().filter(|_| false) {
/// ```
#[test]
fn a_faulted_frame_drops_its_retained_candidate_and_spare() {
    let Some(mut capture) = warm_capture() else {
        return;
    };
    capture.fault_next_frame(GpuFault::Validation);
    capture.mark_dirty(Rect::from_xywh(8.0, 8.0, 8.0, 8.0));
    let rendered = capture.render_scene(&filled(Color::RED));
    assert_eq!(
        gpu_fault(&rendered),
        Some(GpuFault::Validation),
        "{rendered:?}"
    );
    assert!(
        !capture.holds_retained_target(),
        "the faulted frame's retained target is dropped"
    );
    assert_eq!(
        capture.counters(),
        crate::frame::protocol::RasterCounters::default(),
        "a faulted frame reports nothing"
    );
    assert_eq!(capture.owed_full(), Some(RESET), "the debt is owed in full");

    capture
        .render_scene(&filled(Color::BLUE))
        .expect("the next frame draws");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
    assert!(capture.holds_retained_target());
    let pixels = capture.read_rgba().expect("presented image");
    let at = |x: usize, y: usize| &pixels[(y * SIDE as usize + x) * 4..][..4];
    assert_eq!(at(40, 40), [0, 0, 255, 255], "repainted in full");
}

/// The first fault in time names the cause: an out-of-memory fault before a
/// validation error of the same frame settles as out of memory.
#[test]
fn the_first_fault_of_a_frame_names_its_cause() {
    let Some(mut capture) = warm_capture() else {
        return;
    };
    capture.fault_next_frame(GpuFault::OutOfMemory);
    capture.fault_next_frame(GpuFault::Validation);
    capture.mark_full_repaint();
    let rendered = capture.render_scene(&filled(Color::RED));
    assert_eq!(
        gpu_fault(&rendered),
        Some(GpuFault::OutOfMemory),
        "{rendered:?}"
    );
}

/// wgpu's own refusal of the frame's work, on the frame's thread, reaches
/// the frame's outcome as `Validation`; a refusal on another thread during
/// the frame is not the frame's, and the frame is shown.
///
/// Red-check: let the device's handler keep an error from any thread and
/// the second frame fails.
/// ```diff
/// src/device/frame_errors.rs
/// -                    Some(window) if window.thread == thread && window.first.is_none() => {
/// +                    Some(window) if window.first.is_none() => {
/// ```
/// Open no window in `begin_frame_scope` and the first frame is shown.
/// ```diff
/// src/device/domain.rs
/// -        scope.errors = Some(self.errors.open_frame());
/// ```
#[test]
fn a_refused_call_fails_the_frame_only_on_the_frames_thread() {
    let Some(mut capture) = warm_capture() else {
        return;
    };
    capture.refuse_next_frame_call(RefusedCall::CopyOutOfBounds);
    capture.mark_full_repaint();
    let rendered = capture.render_scene(&filled(Color::RED));
    assert_eq!(
        gpu_fault(&rendered),
        Some(GpuFault::Validation),
        "{rendered:?}"
    );

    capture.refuse_next_frame_call(RefusedCall::TextureOnAnotherThread);
    capture.mark_full_repaint();
    let rendered = capture.render_scene(&filled(Color::RED));
    assert!(
        matches!(rendered, Ok(crate::executor::PresentOutcome::Presented)),
        "{rendered:?}"
    );
}

/// A command buffer encoded on another thread is checked by wgpu there,
/// outside the frame's window, and again when the frame's thread submits
/// it: a copy wgpu refuses there still fails the frame, with `Validation`.
///
/// Red-check: open no window in `DeviceDomain::begin_frame_scope` and the
/// frame is presented.
/// ```diff
/// src/device/domain.rs
/// -        scope.errors = Some(self.errors.open_frame());
/// ```
#[test]
fn a_copy_encoded_on_another_thread_fails_the_frame_with_validation() {
    let Some(mut capture) = warm_capture() else {
        return;
    };
    capture.refuse_next_frame_call(RefusedCall::CopyEncodedOnAnotherThread);
    capture.mark_full_repaint();
    let rendered = capture.render_scene(&filled(Color::RED));
    assert_eq!(
        gpu_fault(&rendered),
        Some(GpuFault::Validation),
        "{rendered:?}"
    );
}

/// A frame that unwinds with a fault captured closes its window on the
/// unwind: the fault is kept for the frame's owner, the panic stays the
/// failure, and the debt is owed in full.
///
/// Red-check: keep no fault when the window drops during an unwind and the
/// owner takes none.
/// ```diff
/// src/device/frame_errors.rs
/// -        errors.state.lock().unwound = Some(captured.fault);
/// ```
#[test]
fn a_frame_that_unwinds_after_a_fault_keeps_the_fault_for_its_owner() {
    let Some(mut capture) = warm_capture() else {
        return;
    };
    capture.fault_next_frame(GpuFault::OutOfMemory);
    capture.panic_after_next_record();
    capture.mark_dirty(Rect::from_xywh(8.0, 8.0, 8.0, 8.0));
    let mut unwound = FirstPanic::new();
    let returned = unwound.contain(|| capture.render_scene(&filled(Color::RED)));
    assert!(returned.is_none(), "the frame unwound");
    discard_payload(unwound.into_payload().expect("the panic is held"));
    assert_eq!(
        capture.take_unwound_fault(),
        Some(GpuFault::OutOfMemory),
        "the fault decides the unwound frame's status"
    );
    assert_eq!(capture.take_unwound_fault(), None, "taken once");
    assert_eq!(capture.owed_full(), Some(RESET));
}
