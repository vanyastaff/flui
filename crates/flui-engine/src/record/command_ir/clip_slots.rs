//! Which draws carry the slot their chain is cut by.

use super::{DrawRun, DrawSegment};
use crate::record::{
    clip_chain::ClipForm,
    clip_slot::ClipSlot,
    ink::PixelBox,
};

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

    /// Has the draws that their clip holds whole name no slot: a slot asks for
    /// its shape at every pixel of a draw, and only the pixels a clip's edge lies in
    /// are cut by it (ADR-0489). A run no draw of which names one is told as
    /// [`RecordedRun::uncut`](super::RecordedRun::uncut).
    ///
    /// For runs as they were recorded, each under one chain. The box of a whole run is
    /// known or is measured once for the order of runs as well; the draws of one the clip cuts
    /// are asked one by one, but for the letters of a text, which are many and small.
    pub(crate) fn uncut_held_draws(&mut self, drawn: &mut Vec<PixelBox>) {
        for at in 0..self.runs.len() {
            let run = &self.runs[at];
            if run.clip.form_through(self.attachment_to_root) != ClipForm::Slot {
                continue;
            }
            let kind = run.kind.clone();
            let Some(slot) = self.slot_of_first(&kind) else {
                continue;
            };
            let is_told_by_draw = kind.range().len() > 1 && has_a_box_a_draw(&kind);
            drawn.clear();
            let ink = match run.ink {
                Some(ink) => ink,
                None if is_told_by_draw => self.ink_of_each(&kind, drawn),
                None => self.ink_of(&kind),
            };
            self.runs[at].ink = Some(ink);
            if slot.holds(ink) {
                self.name_no_slot(&kind, |_| true);
                debug_assert!(!self.draws_carry_a_slot(&kind), "{kind:?} keeps its slot");
                self.runs[at].uncut = true;
                continue;
            }
            if !is_told_by_draw {
                continue;
            }
            if drawn.is_empty() {
                self.ink_of_each(&kind, drawn);
            }
            if drawn.len() == kind.range().len() {
                self.name_no_slot(&kind, |at| slot.holds(drawn[at]));
            }
        }
    }

    /// The slot the first draw of `run` carries, which the others of a run under one chain
    /// carry too.
    fn slot_of_first(&self, run: &DrawRun) -> Option<ClipSlot> {
        let first = run.range().start;
        let id = match run {
            DrawRun::Rect(_) => self.rect_batch.instances.get(first)?.clip_id,
            DrawRun::EllipticalRect(_) => self.elliptical_rect_batch.instances.get(first)?.clip_id,
            DrawRun::Circle(_) => self.circle_batch.instances.get(first)?.clip_id,
            DrawRun::Arc(_) => self.arc_batch.instances.get(first)?.clip_id,
            DrawRun::Shadow(_) => self.shadow_batch.instances.get(first)?.clip_id(),
            DrawRun::Glyph(_) | DrawRun::GradientGlyph(_) => {
                self.glyph_batch.instances.get(first)?.clip_id
            }
            DrawRun::LinearGradient(_) => self.linear_gradient_batch.instances.get(first)?.clip_id,
            DrawRun::RadialGradient(_) => self.radial_gradient_batch.instances.get(first)?.clip_id,
            DrawRun::SweepGradient(_) => self.sweep_gradient_batch.instances.get(first)?.clip_id,
            DrawRun::CachedImage(_) => self.cached_images.get(first)?.instance.clip_and_read[0],
            DrawRun::ExternalImage(_) => self.external_images.get(first)?.1.clip_and_read[0],
            DrawRun::Tess(_) => return Some(self.tess_batches.get(first)?.clip),
            DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => {
                return Some(self.resident_mesh_batches.get(first)?.clip);
            }
            DrawRun::ShaderFill(_) => return Some(self.shader_fills.get(first)?.clip),
        };
        self.clip_table.get(id)
    }

    /// Leaves the draws of `run` that `held` names, counted from the first of them, no slot.
    fn name_no_slot(&mut self, run: &DrawRun, held: impl Fn(usize) -> bool) {
        fn each<T>(draws: &mut [T], held: impl Fn(usize) -> bool, uncut: impl Fn(&mut T)) {
            for (at, draw) in draws.iter_mut().enumerate() {
                if held(at) {
                    uncut(draw);
                }
            }
        }
        let range = run.range();
        match run {
            DrawRun::Rect(_) => each(&mut self.rect_batch.instances[range], held, |draw| {
                draw.clip_id = 0;
            }),
            DrawRun::EllipticalRect(_) => {
                let draws = &mut self.elliptical_rect_batch.instances[range];
                each(draws, held, |draw| draw.clip_id = 0);
            }
            DrawRun::Circle(_) => {
                each(&mut self.circle_batch.instances[range], held, |draw| {
                    draw.clip_id = 0;
                });
            }
            DrawRun::Arc(_) => each(&mut self.arc_batch.instances[range], held, |draw| {
                draw.clip_id = 0;
            }),
            DrawRun::Shadow(_) => {
                each(&mut self.shadow_batch.instances[range], held, |draw| {
                    *draw = draw.with_clip_id(0);
                });
            }
            DrawRun::Glyph(_) | DrawRun::GradientGlyph(_) => {
                each(&mut self.glyph_batch.instances[range], held, |draw| {
                    draw.clip_id = 0;
                });
            }
            DrawRun::LinearGradient(_) => {
                let draws = &mut self.linear_gradient_batch.instances[range];
                each(draws, held, |draw| draw.clip_id = 0);
            }
            DrawRun::RadialGradient(_) => {
                let draws = &mut self.radial_gradient_batch.instances[range];
                each(draws, held, |draw| draw.clip_id = 0);
            }
            DrawRun::SweepGradient(_) => {
                let draws = &mut self.sweep_gradient_batch.instances[range];
                each(draws, held, |draw| draw.clip_id = 0);
            }
            DrawRun::CachedImage(_) => each(&mut self.cached_images[range], held, |draw| {
                draw.instance.clip_and_read[0] = 0;
            }),
            DrawRun::ExternalImage(_) => {
                each(
                    &mut self.external_images[range],
                    held,
                    |(_, instance, ..)| {
                        instance.clip_and_read[0] = 0;
                    },
                );
            }
            DrawRun::Tess(_) => each(&mut self.tess_batches[range], held, |batch| {
                batch.clip = ClipSlot::NONE;
            }),
            DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => {
                each(&mut self.resident_mesh_batches[range], held, |batch| {
                    batch.clip = ClipSlot::NONE;
                });
            }
            DrawRun::ShaderFill(_) => each(&mut self.shader_fills[range], held, |fill| {
                fill.clip = ClipSlot::NONE;
            }),
        }
    }
}

/// Whether [`DrawSegment::visit_boxes`] tells one box for each draw of `run`, and there are few
/// enough of them to ask.
const fn has_a_box_a_draw(run: &DrawRun) -> bool {
    match run {
        DrawRun::Rect(_)
        | DrawRun::EllipticalRect(_)
        | DrawRun::Circle(_)
        | DrawRun::Arc(_)
        | DrawRun::Shadow(_)
        | DrawRun::CachedImage(_)
        | DrawRun::ExternalImage(_) => true,
        // A batch or a span may draw nothing, or several boxes.
        DrawRun::LinearGradient(_)
        | DrawRun::RadialGradient(_)
        | DrawRun::SweepGradient(_)
        | DrawRun::Tess(_)
        | DrawRun::ResidentMesh(_)
        | DrawRun::PathTiles(_)
        | DrawRun::ShaderFill(_)
        | DrawRun::Glyph(_)
        | DrawRun::GradientGlyph(_) => false,
    }
}
