//! What cuts each run of a segment: its scissor, the slot its draws carry, or
//! a coverage mask resolved for it.

use super::{DrawRun, DrawSegment, coverage::run_needs_portable};
use crate::{
    error::Result,
    record::{clip_chain::ClipForm, command_ir::RecordedRun},
    replay::{GpuReplay, ReplayContext, clip::MaskFootprint},
};

const IDENTITY_MAPPING: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// The form of `run`'s clip chain where the run's own pass can read it, and
/// [`ClipForm::Mask`] where only a coverage mask can.
///
/// Every family sets its draws' scissor. A slot is read by every family but
/// the shadows, whose instances have none; a run that isolates its coverage
/// ([`run_needs_portable`]) mixes by the mask. Scissors and slots are in root
/// pixels, so an attachment mapped to the root takes masks.
pub(super) fn run_clip(
    device: &wgpu::Device,
    segment: &DrawSegment,
    run: &RecordedRun,
) -> ClipForm {
    let form = run.clip.form();
    if form == ClipForm::Unclipped {
        return form;
    }
    if segment.attachment_to_root != IDENTITY_MAPPING {
        return ClipForm::Mask;
    }
    if form == ClipForm::Slot {
        if matches!(run.kind, DrawRun::Shadow(_)) || run_needs_portable(device, segment, run) {
            return ClipForm::Mask;
        }
        debug_assert!(
            segment.draws_carry_a_slot(&run.kind),
            "BUG: a draw recorded under one rounded clip carries its slot"
        );
    }
    form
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
