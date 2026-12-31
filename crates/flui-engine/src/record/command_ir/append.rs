//! One segment's draws added to another's, after the frame that recorded both is complete.

use smallvec::SmallVec;

use super::{
    CachedImageDraw, DrawRun, DrawSegment, ExternalImage, ExternalSource, GradientRun, RecordedRun,
    ResidentMeshBatch, ScissorRect, ScissorRegion, ShaderFill, TessellatedBatch, is_mixed_alone,
};
use crate::record::{
    batches::GRADIENT_STOPS_PER_SEGMENT,
    budget::BudgetVec,
    cache::ArenaBases,
    clip_chain::ClipForm,
    clip_slot::ClipSlot,
    glyph_quad::GlyphInstance,
    instancing::PlacedGlyphInstance,
    pixel_shift::{NEAR, PixelShift, farthest, moved},
};

/// Every arena of a segment, by the step of [`DrawSegment::append`] that takes it. A new one does not
/// compile before it is named here.
const _: fn(&DrawSegment) = |segment| {
    let DrawSegment {
        // The elements were charged as they were recorded, and a failed recording is not joined.
        budget: _,
        record_error: _,
        // The draws keep their entries, under other numbers.
        clip_table: _,
        // Instances that name a clip, and a gradient's stops.
        rect_batch: _,
        elliptical_rect_batch: _,
        arc_batch: _,
        shadow_batch: _,
        linear_gradient_batch: _,
        radial_gradient_batch: _,
        sweep_gradient_batch: _,
        glyph_batch: _,
        placed_glyph_batch: _,
        // Vertices, indices and stops.
        current_gradient_stops: _,
        gradient_mesh_vertices: _,
        gradient_mesh_indices: _,
        vertices: _,
        indices: _,
        resident_mesh_instances: _,
        textured_mesh_vertices: _,
        textured_mesh_indices: _,
        // Images and fills.
        cached_images: _,
        external_images: _,
        shader_fills: _,
        // The spans that share a scissor, which count from where the ones before them end.
        glyph_scissors: _,
        placed_glyph_scissors: _,
        rect_scissors: _,
        elliptical_rect_scissors: _,
        arc_scissors: _,
        shadow_scissors: _,
        linear_gradient_runs: _,
        radial_gradient_runs: _,
        sweep_gradient_runs: _,
        // Runs and the batches they name.
        tess_batches: _,
        resident_mesh_batches: _,
        runs: _,
        takes_stripes: _,
        has_edges: _,
        // Told between the panes of a recording, which is over.
        parted: _,
        // Given when the frame is lowered.
        shown_beneath: _,
    } = segment;
};

impl DrawSegment {
    /// Adds the draws of `other` after the segment's own, and answers whether it did: not where the
    /// table of clips, the ramp of gradient stops or a `u32` index has no room for both, or either is
    /// refused at replay, and then the segment is as it was.
    ///
    /// The draws take no more of the recording budget, which was charged for them.
    pub(crate) fn append(&mut self, other: &Self) -> bool {
        self.append_moved(other, None)
    }

    /// Whether [`Self::append_moved`] may move the draws: not those a mask cuts or may cut, drawn where its clip
    /// stands, nor those a hard shape cuts ([`ClipSlot::shifted`]), nor the quads of contents and of copies, nor
    /// those that begin so far away that they would land elsewhere ([`NEAR`]).
    pub(crate) fn can_move(&self) -> bool {
        let is_soft = |clip: &ClipSlot| !clip.is_hard();
        let runs = self
            .runs
            .iter()
            .all(|run| !self.may_read_a_mask(run) && !matches!(run.kind, DrawRun::ReadingImage(_)));
        runs && !self.clip_table.holds_a_hard_one()
            && self.tess_batches.iter().all(|batch| is_soft(&batch.clip))
            && (self.resident_mesh_batches.iter()).all(|batch| is_soft(&batch.clip))
            && self.shader_fills.iter().all(|fill| is_soft(&fill.clip))
            && (self.external_images.iter())
                .all(|image| matches!(image.texture, ExternalSource::Application(..)))
            // As far again is more than a picture ever moves.
            && self.farthest_position() < NEAR / 2.0
    }

    /// Whether a mask cuts `run`, or does on some device: draws whose mode keeps coverage apart from colour are
    /// mixed by one in place of the shape they name.
    fn may_read_a_mask(&self, run: &RecordedRun) -> bool {
        if run.form == ClipForm::Mask {
            return true;
        }
        if !run.is_cut_smoothly() {
            return false;
        }
        match &run.kind {
            // The shader of a fill reads the shape itself.
            DrawRun::ShaderFill(_) => false,
            DrawRun::Tess(range) => (self.tess_batches[range.clone()].iter())
                .any(|batch| is_mixed_alone(batch.pipeline_key.blend_mode())),
            DrawRun::ResidentMesh(range) => (self.resident_mesh_batches[range.clone()].iter())
                .any(|batch| is_mixed_alone(batch.pipeline_key.blend_mode())),
            DrawRun::CachedImage(range) => {
                (self.cached_images[range.clone()].iter()).any(|draw| is_mixed_alone(draw.mode))
            }
            kind => (self.gradient_spans(kind)).any(|(_, span)| is_mixed_alone(span.blend)),
        }
    }

    /// How far the farthest place that [`Self::append_moved`] moves lies from the origin of the device along either
    /// axis, in pixels.
    fn farthest_position(&self) -> f32 {
        [
            farthest(self.rect_batch.instances.iter().copied()),
            farthest(self.elliptical_rect_batch.instances.iter().copied()),
            farthest(self.arc_batch.instances.iter().copied()),
            farthest(self.shadow_batch.instances.iter().copied()),
            farthest(self.linear_gradient_batch.instances.iter().copied()),
            farthest(self.radial_gradient_batch.instances.iter().copied()),
            farthest(self.sweep_gradient_batch.instances.iter().copied()),
            farthest(self.glyph_batch.instances.iter().copied()),
            farthest(self.placed_glyph_batch.instances.iter().copied()),
            farthest(self.vertices.iter().copied()),
            farthest(self.resident_mesh_instances.iter().copied()),
            farthest(self.cached_images.iter().map(|draw| draw.instance)),
            farthest(self.external_images.iter().map(|image| image.instance)),
            farthest(self.shader_fills.iter().map(|fill| fill.translate)),
        ]
        .into_iter()
        .fold(0.0, f32::max)
    }

    /// [`Self::append`], each draw of `other` moved `by` with its scissor and its clip, once each names what cuts it
    /// ([`Self::name_what_cuts`]).
    pub(crate) fn append_moved(&mut self, other: &Self, by: Option<PixelShift>) -> bool {
        debug_assert!(
            by.is_none() || other.can_move(),
            "BUG: draws that keep their place are moved"
        );
        debug_assert!(
            self.shown_beneath == 0 && other.shown_beneath == 0,
            "BUG: segments are joined before their frame is lowered"
        );
        if self.recording_result().is_err()
            || other.recording_result().is_err()
            || !self.has_room_for(other)
        {
            return false;
        }
        let Some(clips) = self.take_clips(other, by) else {
            return false;
        };
        let bases = self.arena_bases();
        let clip = |id: u32| clips[id as usize];
        let stops = self.current_gradient_stops.len() as u32;

        extend(
            &mut self.rect_batch.instances,
            &other.rect_batch.instances,
            |one| moved(one, by).with_clip_id(clip(one.clip_id)),
        );
        extend(
            &mut self.elliptical_rect_batch.instances,
            &other.elliptical_rect_batch.instances,
            |one| moved(one, by).with_clip_id(clip(one.clip_id)),
        );
        extend(
            &mut self.arc_batch.instances,
            &other.arc_batch.instances,
            |one| moved(one, by).with_clip_id(clip(one.clip_id)),
        );
        extend(
            &mut self.shadow_batch.instances,
            &other.shadow_batch.instances,
            |one| moved(one, by).with_clip_id(clip(one.clip_id())),
        );
        extend(
            &mut self.linear_gradient_batch.instances,
            &other.linear_gradient_batch.instances,
            |one| {
                moved(one, by)
                    .with_clip_id(clip(one.clip_id))
                    .with_stop_offset(one.stop_offset + stops)
            },
        );
        extend(
            &mut self.radial_gradient_batch.instances,
            &other.radial_gradient_batch.instances,
            |one| {
                moved(one, by)
                    .with_clip_id(clip(one.clip_id))
                    .with_stop_offset(one.stop_offset + stops)
            },
        );
        extend(
            &mut self.sweep_gradient_batch.instances,
            &other.sweep_gradient_batch.instances,
            |one| {
                moved(one, by)
                    .with_clip_id(clip(one.clip_id))
                    .with_stop_offset(one.stop_offset + stops)
            },
        );
        extend(
            &mut self.glyph_batch.instances,
            &other.glyph_batch.instances,
            |one: GlyphInstance| moved(one, by).with_clip_id(clip(one.clip_id())),
        );
        extend(
            &mut self.placed_glyph_batch.instances,
            &other.placed_glyph_batch.instances,
            |one: PlacedGlyphInstance| {
                moved(one, by)
                    .with_clip_id(clip(one.clip_id))
                    .with_stops_after(stops)
            },
        );
        // What names a triangle or a batch goes before the arena it is counted in.
        self.append_images(other, stops, &clip, by);
        self.append_spans(other, &bases, by);
        self.append_runs(other, &bases, by);
        self.append_geometry(other, stops, by);
        self.takes_stripes |= other.takes_stripes;
        self.has_edges = (self.has_edges.zip(other.has_edges)).map(|(one, two)| one || two);
        true
    }

    /// Whether every arena a draw indexes in `u32`, and the ramp of stops, holds what both have.
    fn has_room_for(&self, other: &Self) -> bool {
        let both = |one: usize, two: usize, limit: usize| one.saturating_add(two) <= limit;
        let indexed = [
            (
                self.gradient_mesh_vertices.len(),
                other.gradient_mesh_vertices.len(),
            ),
            (
                self.gradient_mesh_indices.len(),
                other.gradient_mesh_indices.len(),
            ),
            (self.vertices.len(), other.vertices.len()),
            (self.indices.len(), other.indices.len()),
            (
                self.resident_mesh_instances.len(),
                other.resident_mesh_instances.len(),
            ),
            (
                self.textured_mesh_vertices.len(),
                other.textured_mesh_vertices.len(),
            ),
            (
                self.textured_mesh_indices.len(),
                other.textured_mesh_indices.len(),
            ),
        ];
        both(
            self.current_gradient_stops.len(),
            other.current_gradient_stops.len(),
            GRADIENT_STOPS_PER_SEGMENT,
        ) && (indexed.iter()).all(|&(one, two)| both(one, two, u32::MAX as usize))
    }

    /// The entry of the table each entry of `other`'s, moved `by`, stands at here, `None` where the table has no
    /// room for all of them.
    fn take_clips(&mut self, other: &Self, by: Option<PixelShift>) -> Option<SmallVec<[u32; 16]>> {
        let held = self.clip_table.len();
        let mut taken = SmallVec::from_slice(&[0]);
        for id in 1..other.clip_table.len() as u32 {
            let entry = other
                .clip_table
                .get(id)
                .map_or(Some(0), |clip| self.clip_table.intern(cut_at(clip, by)));
            let Some(entry) = entry else {
                self.clip_table.truncate(held);
                return None;
            };
            taken.push(entry);
        }
        Some(taken)
    }

    /// Adds the images and the fills by an image or a program of `other`, before the triangles they
    /// name.
    fn append_images(
        &mut self,
        other: &Self,
        stops: u32,
        clip: &impl Fn(u32) -> u32,
        by: Option<PixelShift>,
    ) {
        self.cached_images
            .extend_unbounded(other.cached_images.iter().map(|draw| CachedImageDraw {
                instance: moved(draw.instance, by).with_clip_id(clip(draw.instance.clip_id())),
                scissor: scissor_at(draw.scissor, by),
                ..draw.clone()
            }));
        self.external_images
            .extend_unbounded(other.external_images.iter().map(|image| ExternalImage {
                instance: moved(image.instance, by).with_clip_id(clip(image.instance.clip_id())),
                scissor: scissor_at(image.scissor, by),
                ..image.clone()
            }));
        let indices = [
            self.gradient_mesh_indices.len() as u32,
            self.textured_mesh_indices.len() as u32,
        ];
        self.shader_fills
            .extend_unbounded(other.shader_fills.iter().map(|fill| {
                ShaderFill {
                    paint: (fill.paint.with_first_stop(|first| first.checked_add(stops)))
                        .expect("BUG: a segment's stops are counted in u32"),
                    geometry: (fill.geometry.rebased(indices, u32::checked_add))
                        .expect("BUG: there is room for both segments' indices"),
                    translate: moved(fill.translate, by),
                    scissor: scissor_at(fill.scissor, by),
                    clip: cut_at(fill.clip, by),
                    ..fill.clone()
                }
            }));
    }

    fn append_geometry(&mut self, other: &Self, stops: u32, by: Option<PixelShift>) {
        extend(
            &mut self.current_gradient_stops,
            &other.current_gradient_stops,
            |stop| stop,
        );
        let meshes = [
            (
                &mut self.gradient_mesh_indices,
                &other.gradient_mesh_indices,
                self.gradient_mesh_vertices.len(),
            ),
            (&mut self.indices, &other.indices, self.vertices.len()),
            (
                &mut self.textured_mesh_indices,
                &other.textured_mesh_indices,
                self.textured_mesh_vertices.len(),
            ),
        ];
        for (indices, more, vertices) in meshes {
            extend(indices, more, |index| index + vertices as u32);
        }
        extend(
            &mut self.gradient_mesh_vertices,
            &other.gradient_mesh_vertices,
            |one| one,
        );
        extend(&mut self.vertices, &other.vertices, |one| moved(one, by));
        extend(
            &mut self.textured_mesh_vertices,
            &other.textured_mesh_vertices,
            |one| one,
        );
        extend(
            &mut self.resident_mesh_instances,
            &other.resident_mesh_instances,
            |one| moved(one, by).with_stops_after(stops),
        );
    }

    /// Adds the spans of instances that share a scissor. The instances of `other` begin at `bases`.
    fn append_spans(&mut self, other: &Self, bases: &ArenaBases, by: Option<PixelShift>) {
        for (spans, more, base) in [
            (
                &mut self.glyph_scissors,
                &other.glyph_scissors,
                bases.glyphs,
            ),
            (
                &mut self.placed_glyph_scissors,
                &other.placed_glyph_scissors,
                bases.placed_glyphs,
            ),
            (&mut self.rect_scissors, &other.rect_scissors, bases.rects),
            (
                &mut self.elliptical_rect_scissors,
                &other.elliptical_rect_scissors,
                bases.elliptical_rects,
            ),
            (&mut self.arc_scissors, &other.arc_scissors, bases.arcs),
            (
                &mut self.shadow_scissors,
                &other.shadow_scissors,
                bases.shadows,
            ),
        ] {
            let mut more = more.iter().peekable();
            // By the rule a recording goes by (`DrawSegment::push_scissor_span`).
            if let Some(last) = spans.last_mut()
                && let Some(first) =
                    more.next_if(|first| scissor_at(first.scissor, by) == last.scissor)
            {
                last.count += first.count;
            }
            spans.extend_unbounded(more.map(|span| ScissorRegion {
                start: span.start + base as u32,
                scissor: scissor_at(span.scissor, by),
                ..span.clone()
            }));
        }
        let indices = self.gradient_mesh_indices.len() as u32;
        for (spans, more, base) in [
            (
                &mut self.linear_gradient_runs,
                &other.linear_gradient_runs,
                bases.linear_gradients,
            ),
            (
                &mut self.radial_gradient_runs,
                &other.radial_gradient_runs,
                bases.radial_gradients,
            ),
            (
                &mut self.sweep_gradient_runs,
                &other.sweep_gradient_runs,
                bases.sweep_gradients,
            ),
        ] {
            spans.extend_unbounded(more.iter().map(|span| GradientRun {
                start: span.start + base as u32,
                form: span.form.after_indices(indices),
                scissor: scissor_at(span.scissor, by),
                ..span.clone()
            }));
        }
    }

    /// Adds the runs of `other`, each apart from the one before it, and the batches they name.
    fn append_runs(&mut self, other: &Self, bases: &ArenaBases, by: Option<PixelShift>) {
        let indices = self.indices.len() as u32;
        let instances = self.resident_mesh_instances.len() as u32;
        self.tess_batches
            .extend_unbounded(other.tess_batches.iter().map(|batch| TessellatedBatch {
                index_start: batch.index_start + indices,
                scissor: scissor_at(batch.scissor, by),
                clip: cut_at(batch.clip, by),
                ..batch.clone()
            }));
        self.resident_mesh_batches
            .extend_unbounded((other.resident_mesh_batches.iter()).map(|batch| {
                ResidentMeshBatch {
                    instance_start: batch.instance_start + instances,
                    scissor: scissor_at(batch.scissor, by),
                    clip: cut_at(batch.clip, by),
                    ..batch.clone()
                }
            }));
        self.runs.extend_unbounded(other.runs.iter().map(|run| {
            let (range, base) = (run.kind.range(), bases.of(&run.kind));
            RecordedRun {
                kind: run.kind.with_range(range.start + base..range.end + base),
                ink: (run.ink).map(|ink| by.map_or(ink, |by| ink.shifted(by))),
                ..run.clone()
            }
        }));
    }
}

fn scissor_at(scissor: ScissorRect, by: Option<PixelShift>) -> ScissorRect {
    scissor.map(|scissor| by.map_or(scissor, |by| by.of_rect(scissor)))
}

fn cut_at(clip: ClipSlot, by: Option<PixelShift>) -> ClipSlot {
    by.map_or(clip, |by| clip.shifted(by))
}

fn extend<T: Copy>(arena: &mut BudgetVec<T>, more: &[T], place: impl Fn(T) -> T) {
    arena.extend_unbounded(more.iter().map(|&one| place(one)));
}
