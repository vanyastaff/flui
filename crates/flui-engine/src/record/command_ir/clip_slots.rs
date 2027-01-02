//! Which draws carry the slot their chain is cut by.

use super::{DrawRun, DrawSegment};
use crate::record::{
    clip_chain::{ClipChain, ClipForm, ClipSubset, what_cuts},
    clip_slot::ClipSlot,
    ink::PixelBox,
};
use smallvec::{SmallVec, smallvec};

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
            DrawRun::Arc(range) => self.arc_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id != 0),
            DrawRun::Shadow(range) => self.shadow_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id() != 0),
            DrawRun::Glyph(range) => self.glyph_batch.instances[range.clone()]
                .iter()
                .all(|draw| draw.clip_id() != 0),
            DrawRun::PlacedGlyph(range) | DrawRun::GradientGlyph(range) => {
                (self.placed_glyph_batch.instances[range.clone()].iter())
                    .all(|draw| draw.clip_id != 0)
            }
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
            DrawRun::ExternalImage(range) | DrawRun::ReadingImage(range) => self.external_images
                [range.clone()]
            .iter()
            .all(|image| image.instance.clip_and_read[0] != 0),
            DrawRun::ShaderFill(range) => self.shader_fills[range.clone()]
                .iter()
                .all(|fill| holds(&fill.clip)),
        }
    }

    /// Has each draw name the one shape of its clip that cuts it, or none where they all hold it
    /// whole: a slot asks for its shape at every pixel of a draw, and a mask is cut, drawn and read
    /// for all of them, while only the pixels a clip's edge lies in are cut by it (ADR-0489).
    /// [`RecordedRun::form`](super::RecordedRun::form) says what is left. A run of which some draw is
    /// cut by two shapes, or by one that has no slot, keeps its mask.
    ///
    /// For runs as they were recorded, each under one chain. The box of a whole run is
    /// known or is measured once for the order of runs as well. The draws of a run the clip
    /// cuts are asked one by one where each has a box ([`has_a_box_a_draw`]).
    pub(crate) fn name_what_cuts(&mut self, drawn: &mut Vec<PixelBox>) {
        let mut asked = ClipChain::default();
        let mut shapes = SmallVec::<[ClipSlot; 2]>::new();
        for at in 0..self.runs.len() {
            let run = &self.runs[at];
            if !matches!(run.form, ClipForm::Slot | ClipForm::Mask) {
                continue;
            }
            // Neighbours are mostly under one chain.
            if run.clip != asked {
                asked = run.clip.clone();
                shapes = asked.shapes().unwrap_or_default();
            }
            if shapes.is_empty() {
                continue;
            }
            let kind = run.kind.clone();
            let is_told_by_draw = kind.range().len() > 1 && has_a_box_a_draw(&kind);
            drawn.clear();
            let ink = match run.ink {
                Some(ink) => ink,
                None if is_told_by_draw => self.ink_of_each(&kind, drawn),
                None => self.ink_of(&kind),
            };
            self.runs[at].ink = Some(ink);
            let clip_subset = what_cuts(&shapes, ink);
            let by_draw = if is_told_by_draw && !matches!(clip_subset, ClipSubset::By(None)) {
                if drawn.is_empty() {
                    self.ink_of_each(&kind, drawn);
                }
                self.name_what_cuts_each(&kind, &shapes, drawn)
            } else {
                None
            };
            let form = by_draw.or_else(|| {
                let (name, form) = match clip_subset {
                    ClipSubset::By(None) => (SlotName::NONE, ClipForm::Scissor),
                    ClipSubset::By(Some(shape)) => {
                        let names = self.names_of(&kind, &shapes, |at| at == shape)?;
                        (names[shape], ClipForm::Slot)
                    }
                    ClipSubset::BySeveral => return None,
                };
                self.name_slots(&kind, |_| name);
                Some(form)
            });
            if let Some(form) = form {
                self.runs[at].form = form;
            }
        }
    }

    /// [`Self::name_what_cuts`] of the draws of `run` one by one, whose boxes are `drawn`; `None`,
    /// with nothing named, where one of them is cut by several of `shapes` or its box is not known.
    fn name_what_cuts_each(
        &mut self,
        run: &DrawRun,
        shapes: &[ClipSlot],
        drawn: &[PixelBox],
    ) -> Option<ClipForm> {
        if drawn.len() != run.range().len() {
            return None;
        }
        let mut cuts: SmallVec<[bool; 2]> = smallvec![false; shapes.len()];
        for &ink in drawn {
            match what_cuts(shapes, ink) {
                ClipSubset::By(None) => {}
                ClipSubset::By(Some(shape)) => cuts[shape] = true,
                ClipSubset::BySeveral => return None,
            }
        }
        // The box around the draws met an edge that none of them does.
        if !cuts.contains(&true) {
            self.name_slots(run, |_| SlotName::NONE);
            return Some(ClipForm::Scissor);
        }
        let names = self.names_of(run, shapes, |shape| cuts[shape])?;
        self.name_slots(run, |at| match what_cuts(shapes, drawn[at]) {
            ClipSubset::By(Some(shape)) => names[shape],
            ClipSubset::By(None) | ClipSubset::BySeveral => SlotName::NONE,
        });
        Some(ClipForm::Slot)
    }

    /// Each of `shapes` with its entry of the table, where the draws of `run` name one and do not
    /// hold the slot itself, and none for one that does not
    /// `cut`; `None`, with the table as it was, where it has no room for them.
    fn names_of(
        &mut self,
        run: &DrawRun,
        shapes: &[ClipSlot],
        cut: impl Fn(usize) -> bool,
    ) -> Option<SmallVec<[SlotName; 2]>> {
        let by_value = matches!(
            run,
            DrawRun::Tess(_)
                | DrawRun::ResidentMesh(_)
                | DrawRun::PathTiles(_)
                | DrawRun::ShaderFill(_)
        );
        let held = self.clip_table.len();
        let names = shapes
            .iter()
            .enumerate()
            .map(|(at, &slot)| {
                if !cut(at) {
                    return Some(SlotName::NONE);
                }
                let id = if by_value {
                    0
                } else {
                    self.clip_table.intern(slot)?
                };
                Some(SlotName { id, slot })
            })
            .collect::<Option<_>>();
        if names.is_none() {
            self.clip_table.truncate(held);
        }
        names
    }

    /// Has each draw of `run`, counted from the first of them, name the slot `name` answers.
    fn name_slots(&mut self, run: &DrawRun, name: impl Fn(usize) -> SlotName) {
        fn each<T>(
            draws: &mut [T],
            name: impl Fn(usize) -> SlotName,
            give: impl Fn(&mut T, SlotName),
        ) {
            for (at, draw) in draws.iter_mut().enumerate() {
                give(draw, name(at));
            }
        }
        let range = run.range();
        match run {
            DrawRun::Rect(_) => each(&mut self.rect_batch.instances[range], name, |draw, name| {
                draw.clip_id = name.id;
            }),
            DrawRun::EllipticalRect(_) => {
                let draws = &mut self.elliptical_rect_batch.instances[range];
                each(draws, name, |draw, name| draw.clip_id = name.id);
            }
            DrawRun::Arc(_) => each(&mut self.arc_batch.instances[range], name, |draw, name| {
                draw.clip_id = name.id;
            }),
            DrawRun::Shadow(_) => {
                each(
                    &mut self.shadow_batch.instances[range],
                    name,
                    |draw, name| {
                        *draw = draw.with_clip_id(name.id);
                    },
                );
            }
            DrawRun::Glyph(_) => {
                each(
                    &mut self.glyph_batch.instances[range],
                    name,
                    |draw, name| {
                        *draw = draw.with_clip_id(name.id);
                    },
                );
            }
            DrawRun::PlacedGlyph(_) | DrawRun::GradientGlyph(_) => {
                each(
                    &mut self.placed_glyph_batch.instances[range],
                    name,
                    |draw, name| {
                        draw.clip_id = name.id;
                    },
                );
            }
            DrawRun::LinearGradient(_) => {
                let draws = &mut self.linear_gradient_batch.instances[range];
                each(draws, name, |draw, name| draw.clip_id = name.id);
            }
            DrawRun::RadialGradient(_) => {
                let draws = &mut self.radial_gradient_batch.instances[range];
                each(draws, name, |draw, name| draw.clip_id = name.id);
            }
            DrawRun::SweepGradient(_) => {
                let draws = &mut self.sweep_gradient_batch.instances[range];
                each(draws, name, |draw, name| draw.clip_id = name.id);
            }
            DrawRun::CachedImage(_) => each(&mut self.cached_images[range], name, |draw, name| {
                draw.instance.clip_and_read[0] = name.id;
            }),
            DrawRun::ExternalImage(_) | DrawRun::ReadingImage(_) => {
                each(&mut self.external_images[range], name, |image, name| {
                    image.instance.clip_and_read[0] = name.id;
                });
            }
            DrawRun::Tess(_) => each(&mut self.tess_batches[range], name, |batch, name| {
                batch.clip = name.slot;
            }),
            DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => {
                each(
                    &mut self.resident_mesh_batches[range],
                    name,
                    |batch, name| {
                        batch.clip = name.slot;
                    },
                );
            }
            DrawRun::ShaderFill(_) => each(&mut self.shader_fills[range], name, |fill, name| {
                fill.clip = name.slot;
                fill.is_unclipped = name.slot.is_none();
            }),
        }
    }
}

/// A slot and its entry of the clip table, 0 for no slot and for draws that hold the slot itself.
#[derive(Clone, Copy)]
struct SlotName {
    id: u32,
    slot: ClipSlot,
}

impl SlotName {
    /// Names no slot.
    const NONE: Self = Self {
        id: 0,
        slot: ClipSlot::NONE,
    };
}

/// Whether [`DrawSegment::visit_boxes`] tells one box for each draw of `run`, and there are few
/// enough of them to ask.
const fn has_a_box_a_draw(run: &DrawRun) -> bool {
    match run {
        DrawRun::Rect(_)
        | DrawRun::EllipticalRect(_)
        | DrawRun::Arc(_)
        | DrawRun::Shadow(_)
        | DrawRun::CachedImage(_)
        | DrawRun::ExternalImage(_)
        | DrawRun::ReadingImage(_) => true,
        // A batch or a span may draw nothing, or several boxes.
        DrawRun::LinearGradient(_)
        | DrawRun::RadialGradient(_)
        | DrawRun::SweepGradient(_)
        | DrawRun::Tess(_)
        | DrawRun::ResidentMesh(_)
        | DrawRun::PathTiles(_)
        | DrawRun::ShaderFill(_)
        | DrawRun::Glyph(_)
        | DrawRun::PlacedGlyph(_)
        | DrawRun::GradientGlyph(_) => false,
    }
}
