//! Whether the draws of a run carry the slot their chain is cut by.

use super::{DrawRun, DrawSegment};
use crate::record::clip_slot::ClipSlot;

impl DrawSegment {
    /// Whether every draw of `run` names a slot of the clip table, or holds
    /// one of its own: what a chain of the form [`ClipForm::Slot`] leaves on
    /// the draws recorded under it.
    ///
    /// [`ClipForm::Slot`]: crate::record::clip_chain::ClipForm::Slot
    pub(crate) fn draws_carry_a_slot(&self, run: &DrawRun) -> bool {
        let holds = |clip: &ClipSlot| !clip.is_none();
        match run {
            DrawRun::Rect(range) => self.rect_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::EllipticalRect(range) => self.elliptical_rect_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::Circle(range) => self.circle_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::Arc(range) => self.arc_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::Shadow(range) => self.shadow_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id() != 0),
            DrawRun::Glyph(range) | DrawRun::GradientGlyph(range) => self.glyph_batch.instances
                [range.clone()]
            .iter()
            .all(|draw| draw.clip_id != 0),
            DrawRun::LinearGradient(range) => self.linear_gradient_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::RadialGradient(range) => self.radial_gradient_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::SweepGradient(range) => self.sweep_gradient_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::Tess(range) => self.tess_batches[range.clone()]
                .iter()
                .all(|batch| holds(&batch.clip)),
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => self.resident_mesh_batches
                [range.clone()]
            .iter()
            .all(|batch| holds(&batch.clip)),
            DrawRun::CachedImage(range) => self.cached_images[range.clone()]
                .iter()
                .all(|draw| draw.instance.clip_and_read[0] != 0),
            DrawRun::ExternalImage(range) => self.external_images[range.clone()]
                .iter()
                .all(|(_, instance, _, _)| instance.clip_and_read[0] != 0),
            DrawRun::ShaderFill(range) => self.shader_fills[range.clone()]
                .iter()
                .all(|fill| holds(&fill.clip)),
        }
    }
}
