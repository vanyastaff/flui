//! What cuts each run of a segment: its scissor, the slot its draws carry, or
//! a coverage mask resolved for it.

use super::{
    DrawRun, DrawSegment, coverage::run_needs_portable, shader_fills::draws_over_a_region,
};
use crate::{
    error::Result,
    record::{clip_chain::ClipForm, command_ir::RecordedRun},
    replay::{GpuReplay, ReplayContext, clip::MaskFootprint},
};

/// The form of `run`'s clip chain where the run's own pass can read it, and
/// [`ClipForm::Mask`] where only a coverage mask can.
///
/// Every family sets its draws' scissor and reads their slots; a run that isolates its coverage
/// ([`run_needs_portable`]) mixes by the mask, but for the fills of shaders,
/// whose own coverage the slot is folded into. Scissors and slots are in root
/// pixels, so an attachment mapped to the root takes masks.
pub(super) fn run_clip(
    device: &wgpu::Device,
    segment: &DrawSegment,
    run: &RecordedRun,
) -> ClipForm {
    let form = run.clip.form_through(segment.attachment_to_root);
    if form == ClipForm::Slot && run.uncut {
        // The clip holds its draws, whose scissors say the rest of the chain.
        return ClipForm::Scissor;
    }
    let reads_slot = match run.kind {
        DrawRun::ShaderFill(_) => true,
        _ => !run_needs_portable(device, segment, run),
    };
    if form == ClipForm::Slot && !reads_slot {
        return ClipForm::Mask;
    }
    form
}

/// Whether `run` reads a coverage mask over the segment's own target. The fills that are drawn
/// over regions of it bind their masks there (`GpuReplay::over_region`).
pub(super) fn reads_a_mask(
    device: &wgpu::Device,
    segment: &DrawSegment,
    run: &RecordedRun,
) -> bool {
    let over_regions = match &run.kind {
        DrawRun::ShaderFill(range) => segment.shader_fills[range.clone()]
            .iter()
            .all(draws_over_a_region),
        _ => false,
    };
    !over_regions && run_clip(device, segment, run) == ClipForm::Mask
}

impl GpuReplay {
    /// The binding `recorded`'s draws read their mask through, resolved over
    /// `footprint`, the pixels they can write; the binding of no clip where
    /// their scissor or slot is the clip.
    pub(super) fn prepare_run_binding(
        &mut self,
        segment: &DrawSegment,
        recorded: &RecordedRun,
        footprint: Option<MaskFootprint>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<wgpu::BindGroup> {
        if run_clip(ctx.device, segment, recorded) == ClipForm::Mask {
            self.prepare_clip_binding(segment, &recorded.clip, footprint, ctx)
        } else {
            self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        }
    }
}
