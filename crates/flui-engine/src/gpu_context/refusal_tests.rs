//! A context's frames the device refused (ADR-0460 §2): each frame path
//! returns `Error::Gpu`, the painter and the slot's external textures are let
//! go, and a frame out of memory gives back what `Critical` pressure does,
//! once the painter is back, on every exit.

use flui_foundation::{
    GpuFault,
    panic::{FirstPanic, discard_payload},
};
use flui_layer::{DamageRegion, FullReason};

use super::GpuContext;
use super::tests::{
    configures_refused, context_or_skip, frame_after, noop_context_with_a_scripted_window,
    one_chunk_scene, square_and_glyph, window_frame,
};
use crate::error::Error;
use crate::executor::{PresentOutcome, RasterBackend, SlotId, SlotMint};
use crate::testing::ScriptedAcquire;

fn fault_of<T: std::fmt::Debug>(answered: &crate::error::Result<T>) -> Option<GpuFault> {
    match answered {
        Err(Error::Gpu { fault, .. }) => Some(*fault),
        _ => None,
    }
}

/// A context with one offscreen slot of 32 by 32 that drew one frame, so its
/// painter holds a recording.
fn offscreen_context() -> Option<(GpuContext, SlotId)> {
    let mut context = context_or_skip()?;
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .attach_offscreen(slot, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the slot attaches");
    offscreen_frame(&mut context, slot).expect("a clean frame");
    assert!(context.kept_recordings().is_some(), "the painter is back");
    Some((context, slot))
}

fn offscreen_frame(context: &mut GpuContext, slot: SlotId) -> crate::error::Result<PresentOutcome> {
    context.render(
        slot,
        super::tests::drawn_frame(),
        &one_chunk_scene(),
        DamageRegion::Full(FullReason::FirstFrame),
        flui_layer::TrackTime::REST,
    )
}

/// An upload the device refuses runs before the window slot's frame opens
/// its window, under a window of its own: the frame settles with the
/// upload's fault, out of memory here, before it draws, and is not shown.
///
/// Red-check: put `prepare_textures` back in place of
/// `prepare_textures_watched` in `GpuContext::draw_window` and the frame is
/// presented.
#[test]
fn an_upload_that_runs_out_of_memory_settles_as_out_of_memory() {
    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = super::tests::drawn_frame();
    let (answered, _) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );

    context.fault_next_upload(GpuFault::OutOfMemory);
    let second = frame_after(first);
    let (answered, _) = window_frame(
        &mut context,
        slot,
        second,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::OutOfMemory),
        "{answered:?}"
    );
    assert_eq!(shown.announced_presents(), [Some(first)], "not presented");
    assert_eq!(context.critical_reclaims(), 1, "out of memory reclaims");

    // The executor owes the slot a full frame once one was not shown.
    let (answered, _) = window_frame(
        &mut context,
        slot,
        frame_after(second),
        &scene,
        DamageRegion::Full(FullReason::Resync(flui_layer::ResyncReason::RasterReset)),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(configures_refused(&refused), 0);
}

/// A window frame whose window caught a fault is neither presented nor
/// committed: the painter is let go, and the next frame, though its scene
/// is unchanged, repaints the whole window with a new painter.
///
/// Red-check: put the painter back after `Error::Gpu` in
/// `GpuContext::draw_window` and it keeps its recordings; present after the
/// fault in `WindowSlot::present` and the window announces the frame.
#[test]
fn a_faulted_window_frame_is_neither_presented_nor_committed() {
    let (mut context, slot, shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene = square_and_glyph();
    let first = super::tests::drawn_frame();
    let (answered, _) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert!(context.kept_recordings().is_some());

    context.fault_next_frame(GpuFault::Validation);
    let second = frame_after(first);
    let (answered, counters) = window_frame(
        &mut context,
        slot,
        second,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::Validation),
        "{answered:?}"
    );
    assert_eq!(shown.announced_presents(), [Some(first)], "not presented");
    assert_eq!(counters, None, "a faulted frame reports nothing");
    assert_eq!(context.kept_recordings(), None, "the painter is let go");
    assert_eq!(
        context.critical_reclaims(),
        0,
        "only out of memory reclaims"
    );

    // The scene is unchanged: only the debt the faulted frame gave back
    // makes this frame draw.
    let third = frame_after(second);
    let (answered, counters) =
        window_frame(&mut context, slot, third, &scene, DamageRegion::Unchanged);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "the frame after the fault repaints: {answered:?}"
    );
    assert_eq!(shown.announced_presents(), [Some(first), Some(third)]);
    assert_eq!(
        counters.map(|counters| counters.region_passes),
        Some(0),
        "in full"
    );
    assert_eq!(configures_refused(&refused), 0);
}

/// A frame out of GPU memory gives back what `Critical` pressure does once
/// its painter is let go, whether it returned the fault or unwound after
/// it; a frame with another fault reclaims nothing.
///
/// Red-check: reclaim before `keep_pipelines` lets the painter go, or skip
/// `after_unwound_fault`, and the unwound frame does not reclaim.
#[test]
fn an_out_of_memory_frame_reclaims_the_painters_caches_once_it_is_back_on_every_exit() {
    let Some((mut context, slot)) = offscreen_context() else {
        return;
    };

    context.fault_next_frame(GpuFault::OutOfMemory);
    let answered = offscreen_frame(&mut context, slot);
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::OutOfMemory),
        "{answered:?}"
    );
    assert_eq!(context.kept_recordings(), None, "the painter is let go");
    assert_eq!(context.critical_reclaims(), 1);

    offscreen_frame(&mut context, slot).expect("a clean frame");
    context.fault_next_frame(GpuFault::OutOfMemory);
    context.panic_in_next_frame();
    let mut unwound = FirstPanic::new();
    let returned = unwound.contain(|| offscreen_frame(&mut context, slot));
    assert!(returned.is_none(), "the frame unwound");
    discard_payload(unwound.into_payload().expect("the panic is held"));
    assert_eq!(context.kept_recordings(), None, "the painter is let go");
    assert_eq!(context.critical_reclaims(), 2, "the unwound frame reclaims");
    assert_eq!(
        context.take_unwound_fault(),
        Some(GpuFault::OutOfMemory),
        "the fault is kept for the executor"
    );

    offscreen_frame(&mut context, slot).expect("a clean frame");
    context.fault_next_frame(GpuFault::Validation);
    let answered = offscreen_frame(&mut context, slot);
    assert_eq!(
        fault_of(&answered),
        Some(GpuFault::Validation),
        "{answered:?}"
    );
    assert_eq!(
        context.critical_reclaims(),
        2,
        "only out of memory reclaims"
    );
}

/// The kit's `RefusedCalls` reads the log the domain's handler keeps and
/// installs no handler of its own, so with it in place a refused call is
/// both in its log and in the window open on the thread.
///
/// Red-check: have `RefusedCalls::of` install its own handler through
/// `on_uncaptured_error` and the window keeps no fault.
#[test]
fn refused_calls_read_the_window_log_and_keep_the_frame_errors_writer() {
    let (context, _slot, _shown, refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let _ = refused.take();
    let errors = context.domain.frame_errors();
    let window = errors.open();
    let _refused = context
        .domain
        .device()
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("refused"),
            size: wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
    let kept = window.close();
    assert_eq!(
        kept.map(|captured| captured.fault),
        Some(GpuFault::Validation)
    );
    assert_eq!(refused.take().len(), 1, "the log has the refusal");
}

/// A headless capture's frame, which runs through the context's offscreen
/// path, returns the device's refusal as `Error::Gpu`.
#[test]
fn a_headless_capture_returns_the_frames_gpu_fault() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    renderer.context().fault_next_frame(GpuFault::Internal);
    let answered = renderer.render_scene(&square_and_glyph(), (32, 32));
    assert_eq!(fault_of(&answered), Some(GpuFault::Internal));
    renderer
        .render_scene(&square_and_glyph(), (32, 32))
        .expect("the next capture draws");
}
